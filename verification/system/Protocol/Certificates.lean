import Model.Liveness
import Model.Reader
import Model.Approval
import Model.Refinement
import Model.Submission
import Model.Flow
import Model.Completion
import Model.Worker
import Model.Admission
import Model.SynchronizedOutput
import Protocol.Channel

/-!
# Proof dependencies

Reject unchecked solver results, including a fallback to a trusted IC3 step.
-/

run_cmd
  let extensional := [``propext]
  let quotient := ``Quot.sound :: extensional
  let classical := ``Classical.choice :: quotient
  for (allowed, results) in [
      ([], [``Kade.Worker.failed_input_preserves_capture]),
      (extensional, [``Kade.Network.Channel.write_committed, ``Kade.Network.Channel.write_enqueues,
        ``Kade.Flow.output_order, ``Kade.TerminalBlock.attach_once,
        ``Kade.Worker.finished_iff_capture, ``Kade.TerminalBlock.overrun_rejects_keyboard]),
      (quotient, [``Kade.TerminalBlock.record_completion, ``Kade.Attachment.valid_of_trace]),
      (classical, [``Kade.Worker.shutdown, ``Kade.SynchronizedOutput.eof_releases_once,
        ``Kade.Network.Submission.same_stream,
        ``Kade.Network.Submission.at_most_once, ``Kade.Refinement.reachable_iff, ``Kade.Refinement.drain_pending,
        ``Kade.Refinement.poll_exact, ``Kade.Approval.consumed, ``Kade.Approval.at_most_once,
        ``Kade.Reader.cancel_stops_refills,
        ``Kade.Reader.idle_never_waits, ``Kade.Reader.poll_requires_work,
        ``Kade.Network.Channel.delivery, ``Kade.liveness,
        ``Kade.Completion.dismissal_keeps_result, ``Kade.Completion.early_failure,
        ``Kade.Completion.background_never_waits,
        ``Kade.Worker.written_in_window, ``Kade.Worker.stale_confirmation,
        ``Kade.Worker.confirmation_preserves_text, ``Kade.Worker.paste_no_escape,
        ``Kade.Worker.overrun_rejected, ``Kade.TerminalBlock.overrun_persists,
        ``Kade.SynchronizedOutput.fixed_deadline, ``Kade.SynchronizedOutput.timeout_clears_hold])] do
    for decl in results do
      for ax in ← Lean.collectAxioms decl do
        unless ax ∈ allowed do
          throwError "{decl} depends on unexpected axiom {ax}"
