use super::{ControlWatch, Frame, Pane, ProcessEvent, TerminalProcess, ViewerInput, grid};
use kade_protocol::terminal::{
    CONTROL_CLAIM, CONTROL_STATE, CONTROL_STATUS, CONTROL_WATCH, Claim, FIT, FOCUS_REPORT,
    GridSize, INPUT_FENCE, INTENT, Intent, SIZE_CLAIM, USER_INPUT, VIEW_PROGRESS, ViewInput,
};
use kade_session::terminal::{ClientKey, Grid};
use kade_terminal::{CellSize, Engine};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(super) struct PasteSlot {
    last: u64,
    staged: Option<(u64, String, bool)>,
}

impl PasteSlot {
    fn stage(&mut self, number: u64, applied: u64, text: String, bracketed: bool) -> bool {
        self.staged = None;
        if number <= self.last {
            return false;
        }
        self.last = number;
        self.staged = Some((applied, text, bracketed));
        true
    }

    fn confirm(&self, number: u64, applied: u64) -> Option<Intent> {
        let (position, text, mode) = self.staged.as_ref()?;
        (number == self.last && *position == applied).then(|| Intent::Paste {
            text: text.clone(),
            approved: Some(*mode),
        })
    }
}

impl Pane {
    fn submit_intent(&mut self, pending: ViewerInput) {
        let Some(index) = self.block.viewers.iter().position(|v| v.id == pending.id) else {
            return;
        };
        let input = serde_json::from_slice::<ViewInput>(&pending.bytes)
            .ok()
            .filter(|v| self.block.current_input(pending.id, v.applied));
        let viewer = &mut self.block.viewers[index];
        let intent = match input {
            Some(ViewInput {
                applied,
                intent:
                    Intent::Stage {
                        number,
                        text,
                        bracketed,
                    },
            }) => {
                if !viewer.paste.stage(number, applied, text, bracketed) {
                    viewer.input_rejected = true;
                }
                super::respond(&pending.accepted, ());
                return;
            }
            Some(ViewInput {
                applied,
                intent: Intent::Confirm(number),
            }) => viewer.paste.confirm(number, applied),
            other => other.map(|v| v.intent),
        };
        let bytes = intent.and_then(|intent| self.block.engine()?.admit(intent).ok().flatten());
        if let Some(bytes) = bytes.filter(|bytes| bytes.len() <= super::writer::USER_BYTES) {
            self.pending_input = pending.enqueue_encoded(&self.writer, bytes, None);
            if self.pending_input.is_some() {
                return;
            }
        } else {
            self.block.viewers[index].input_rejected = true;
            super::respond(&pending.accepted, ());
        }
        self.block.viewers[index].paste.staged = None;
    }

    pub(super) fn viewer_message(
        &mut self,
        id: u64,
        op: u8,
        bytes: &[u8],
        active: bool,
        report: &impl Fn(ProcessEvent<'_>),
    ) {
        let Some(index) = self.block.viewers.iter().position(|v| v.id == id) else {
            return;
        };

        let viewer = &mut self.block.viewers[index];
        match (op, bytes) {
            (b'f', []) => {
                report(ProcessEvent::Focused(id));
                if !active {
                    self.control.focus(&mut self.block.viewers, index);
                }
            }
            (CONTROL_CLAIM, _) => {
                if let Some((claim, key)) = Claim::decode(bytes) {
                    self.control.claim(
                        &mut self.block.viewers,
                        index,
                        claim,
                        ClientKey(u128::from_be_bytes(key)),
                    );
                }
            }
            (INPUT_FENCE, []) if !viewer.plain => {
                if !viewer.publish(Frame::new(INPUT_FENCE, Vec::new())) {
                    self.block.viewers.remove(index);
                }
            }
            (CONTROL_WATCH, []) => viewer.control_watch = Some(ControlWatch::Pending),
            (SIZE_CLAIM, [action]) if let Some(claim) = Claim::action(*action) => {
                viewer.claim_size(&mut self.sizing, claim);
            }
            (b's' | FIT, _) if let Some(grid) = GridSize::decode(bytes) => {
                viewer.size = Some(grid);
                if op == FIT {
                    viewer.fit(&mut self.sizing);
                }
            }
            (VIEW_PROGRESS, _)
                if !viewer.plain
                    && let Ok(count) = bytes.try_into() =>
            {
                let applied = u64::from_be_bytes(count);
                if applied <= viewer.delivery.issued() && viewer.applied.is_none_or(|n| applied > n)
                {
                    viewer.applied = Some(applied);
                }
            }
            (b'g', []) if !viewer.plain => viewer.can_resize = true,
            _ => {
                self.block.viewers.remove(index);
            }
        }
    }

    pub(super) fn viewer_input(
        &mut self,
        data: ViewerInput,
        owner: Option<u64>,
    ) -> ControlFlow<(), Option<ViewerInput>> {
        let Some(index) = self.block.viewers.iter().position(|v| v.id == data.id) else {
            return ControlFlow::Continue(None);
        };

        let allowed = owner == Some(data.id)
            || (data.kind == USER_INPUT && self.control.focus(&mut self.block.viewers, index));
        if allowed && !self.lifecycle.held() {
            return ControlFlow::Continue(Some(data));
        }

        super::respond(&data.accepted, ());
        if allowed
            && data.kind == INTENT
            && matches!(
                serde_json::from_slice::<ViewInput>(&data.bytes),
                Ok(ViewInput { applied,intent: Intent::Key(key) }) if self.block.current_input(data.id,applied) && super::completion::dismiss_key(&key)
            )
        {
            return ControlFlow::Break(());
        }
        if allowed
            && matches!(data.kind, USER_INPUT | b'i')
            && super::completion::dismisses_held_job(&data.bytes)
        {
            return ControlFlow::Break(());
        }

        ControlFlow::Continue(None)
    }

    fn reconcile_input_owner(&mut self) {
        self.control.reconcile(&self.block.viewers);
        let active = self
            .control
            .current(&self.block.viewers)
            .map(|viewer| viewer.id);

        if let Some((id, token)) = &self.focus_reports
            && (active != Some(*id) || Arc::weak_count(token) == 0 || !self.tracks_focus())
        {
            self.focus_reports = None;
        }

        if let Some(pending) = self
            .pending_input
            .take_if(|pending| Some(pending.id) != active)
        {
            self.block.viewers.retain(|viewer| viewer.id != pending.id);
            self.control.reconcile(&self.block.viewers);
        }
    }

    pub(super) fn sync_viewers(&mut self, shell: &TerminalProcess, input: Option<ViewerInput>) {
        self.reconcile_input_owner();
        if let Some(data) = input {
            debug_assert!(
                self.pending_input.is_none(),
                "A second input would overwrite pending input"
            );
            self.pending_input = Some(data);
        }

        if self.lifecycle.accepts_changes() {
            if let Some(wanted) = self.requested_size() {
                self.resize(shell, wanted);
            }
            self.flush_input();
            self.flush_replies();
        } else {
            if let Some(pending) = self.pending_input.take() {
                super::respond(&pending.accepted, ());
            }
            self.focus_reports = None;
        }

        self.control.reconcile(&self.block.viewers);
        self.report_control();
        shell
            .attachments
            .store(self.block.viewers.len(), Ordering::Relaxed);
    }

    fn resize(&mut self, shell: &TerminalProcess, grid: Grid) {
        let (width, height) = grid.cells();
        let cells = CellSize::new(width, height).expect("validated terminal cells");
        let Some(pty) = self.lifecycle.pty() else {
            return;
        };
        if pty.resize(grid::measured(grid)).is_err() {
            return;
        }

        shell
            .wide
            .store(grid::is_wide(grid.into()), Ordering::Relaxed);
        let replies = self.host_replies().then_some(&mut self.writer);
        self.block.resize(grid, cells, replies);
    }

    fn tracks_focus(&self) -> bool {
        self.lifecycle.reading() && self.block.engine().is_some_and(Engine::reports_focus)
    }

    fn flush_input(&mut self) {
        let Some(pending) = self.pending_input.take() else {
            return;
        };
        if self
            .control
            .current(&self.block.viewers)
            .is_none_or(|viewer| viewer.id != pending.id)
        {
            return;
        }
        if pending.kind == FOCUS_REPORT {
            let bytes = match pending.bytes.as_slice() {
                [0] if self.tracks_focus() => b"\x1b[O",
                [1] if self.tracks_focus() => b"\x1b[I",
                _ => {
                    super::respond(&pending.accepted, ());
                    return;
                }
            };
            let (_, token) = self
                .focus_reports
                .get_or_insert_with(|| (pending.id, Arc::new(())));
            self.pending_input =
                pending.enqueue_encoded(&self.writer, bytes.to_vec(), Some(Arc::downgrade(token)));
            return;
        }

        if pending.kind == INTENT {
            self.submit_intent(pending);
            return;
        }

        self.pending_input = pending.enqueue(&self.writer);
    }

    fn report_control(&mut self) {
        let after_id = self
            .control
            .current(&self.block.viewers)
            .map(|viewer| viewer.id);

        for viewer in &mut self.block.viewers {
            if Some(viewer.id) != after_id {
                viewer.paste.staged = None;
            }
            if viewer.input_rejected
                && viewer
                    .output
                    .try_send(Frame::new(INTENT, Vec::new()))
                    .is_ok()
            {
                viewer.input_rejected = false;
            }
            viewer.report_size(self.sizing.holder());
            let Some(binding) = &mut viewer.control else {
                continue;
            };

            let next = self.control.status(viewer.id, after_id);
            if binding.reported != Some(next)
                && viewer
                    .output
                    .try_send(Frame::new(CONTROL_STATE, Arc::<[u8]>::from([next as u8])))
                    .is_ok()
            {
                binding.reported = Some(next);
            }
        }

        if self
            .block
            .viewers
            .iter()
            .any(|viewer| viewer.control_watch.is_some())
        {
            let status = self.control.summary(&self.block.viewers);
            let mut frame = None;

            for viewer in &mut self.block.viewers {
                let Some(watch) = &mut viewer.control_watch else {
                    continue;
                };
                if matches!(watch, ControlWatch::Reported(previous) if previous == &status) {
                    continue;
                }

                let frame = frame.get_or_insert_with(|| {
                    Frame::new(
                        CONTROL_STATUS,
                        serde_json::to_vec(&status).expect("serialize pane control status"),
                    )
                });

                if viewer.output.try_send(frame.clone()).is_ok() {
                    *watch = ControlWatch::Reported(status.clone());
                }
            }
        }
    }
}
