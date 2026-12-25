use super::{FLOAT_EDGE, GridSize, Rig, ShellGeometry};
use crate::fixture::{self, Process, WAIT};
use crate::wayland::Rect;
use anyhow::{Result, ensure};
use nix::unistd::Pid;
use std::thread;
use std::time::Duration;

const SIDEBAR: u32 = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;

struct Grid {
    _app: Process,
    rig: Rig,
    window: u64,
    area: Rect,
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_drag_title_in_one_tab() -> Result<()> {
    Grid::open(false)?.rearrange()
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_drag_title_in_shared_tab() -> Result<()> {
    Grid::open(true)?.rearrange()
}

impl Grid {
    fn open(hosted: bool) -> Result<Self> {
        let rig = if hosted {
            Rig::with_host()?
        } else {
            Rig::try_new()?
        };
        let (app, window) = if hosted {
            rig.open_host()?
        } else {
            rig.open(&["--local"])?
        };
        rig.display.resize(window, 1100, 700)?;

        if hosted {
            let bootstrap = rig.shell_pid("bootstrap shell")?;
            rig.pick_result(window, "alt+p", "New tab")?;
            assert_ne!(rig.shell_pid("source tab")?, bootstrap);
        }

        let mut area = rig.display.geometry(window)?;
        area.x += SIDEBAR;
        area.width -= SIDEBAR;

        Ok(Self {
            _app: app,
            rig,
            window,
            area,
        })
    }

    fn pointer(&self, x: u32, y: u32) -> Result<()> {
        self.rig.display.move_pointer_in(self.area, x, y)
    }

    fn pixels(&self) -> Result<image::RgbImage> {
        self.rig.display.pixels(self.area)
    }

    fn sample(&self, x: u32, y: u32) -> Result<[u8; 3]> {
        Ok(self.pixels()?.get_pixel(x, y).0)
    }

    fn screenshot(&self, file: &str) -> Result<()> {
        self.rig.screenshot(Some(self.window), file)
    }

    fn check(&self, x: u32, y: u32, name: &str, expected: Pid) -> Result<()> {
        self.pointer(x, y)?;
        self.rig.display.click()?;
        self.rig.expect_shell(expected, name)
    }

    fn drag_title(&self, from: u32, x: u32, y: u32) -> Result<()> {
        self.pointer(from, 21)?;
        self.rig.display.press()?;
        self.pointer(from + 18, 32)?;
        self.pointer(x, y + 1)?;
        self.pointer(x, y)
    }

    fn rearrange(&self) -> Result<()> {
        let rig = &self.rig;
        let display = &rig.display;
        let width = self.area.width;

        let first = rig.shell_pid("left shell")?;
        rig.palette("Split pane right")?;
        let second = rig.fitted_shell("second")?;
        ensure!(first != second.pid);

        let marker = width - 38;
        let base = self.sample(marker, 220)?;
        self.drag_title(46, width * 3 / 4, 320)?;
        fixture::until("the center drop previews swapping the panes", || {
            Ok(self.sample(marker, 220)? != base)
        })?;
        self.screenshot("swap-preview.png")?;

        display.keys(&["Escape"])?;
        fixture::until(
            "Escape removes the highlight while the pointer is held",
            || Ok(self.sample(marker, 220)? == base),
        )?;
        display.release()?;
        self.check(90, 120, "cancel", first)?;
        let left_size = rig.pty_size(first)?;

        rig.cmd(r"printf '\033[48;2;12;207;123m          \033[0m\n'")?;
        fixture::until("the first pane has a visible marker", || {
            rig.has_color(self.window, [12, 207, 123], 500)
        })?;

        self.drag_title(46, width * 3 / 4, 320)?;
        display.release()?;
        fixture::until("the first pane moves to the right on release", || {
            let image = self.pixels()?;
            Ok((40..330).any(|y| image.get_pixel(width / 2 + 42, y).0 == [12, 207, 123]))
        })?;
        self.check(width - 90, 120, "swap-right", first)?;
        self.check(90, 120, "swap-left", second.pid)?;

        let base = self.sample(60, 490)?;
        self.drag_title(width / 2 + 46, width / 4, self.area.height - 38)?;
        fixture::until("the bottom drop highlights the lower half", || {
            let image = self.pixels()?;
            Ok(image.get_pixel(60, 490).0 != base
                && image.get_pixel(width - 60, 490).0 != base
                && image.get_pixel(60, 304).0 == base)
        })?;
        self.screenshot("split-below-preview.png")?;

        display.release()?;
        fixture::until("both shells resize before any input", || {
            let upper = rig.pty_size(second.pid)?;
            let lower = rig.pty_size(first)?;
            Ok([upper, lower]
                .iter()
                .all(|size| size.columns > second.size.columns && size.rows < second.size.rows))
        })?;

        let moved = rig.shell_geometry("moved")?;
        ensure!(moved.pid == first);
        self.check(width - 90, 120, "dropped-top", second.pid)?;
        self.check(90, self.area.height - 120, "dropped-bottom", first)?;
        self.screenshot("split-below.png")?;

        self.pointer(150, self.area.height - 110)?;
        display.platform_drag(false, || {
            self.pointer(180, self.area.height - 120)?;
            self.pointer(32, 170)
        })?;

        let restored = rig.resized_shell("body-drop", Some(moved.size))?;
        ensure!(
            restored.pid == first
                && restored.size == left_size
                && rig.pty_size(second.pid)? == second.size,
            "Expected shell {first:?} at {left_size:?} after the drop, got {restored:?}",
        );
        self.check(90, 120, "left-again", first)?;
        self.check(width - 90, 120, "right-again", second.pid)?;

        self.dock_above(first, &second, moved.size)
    }

    fn dock_above(&self, first: Pid, second: &ShellGeometry, expected: GridSize) -> Result<()> {
        let rig = &self.rig;
        let display = &rig.display;
        let width = self.area.width;

        rig.palette("Float or dock pane")?;
        let (x, y) = (width / 5, self.area.height / 7);
        fixture::until("second shell floats", || {
            Ok(self.sample(x + 90, y)? == FLOAT_EDGE)
        })?;

        self.pointer(x + 110, y + 130)?;
        display.platform_drag(true, || self.pointer(x + 170, y + 160))?;
        fixture::until("moving from the body keeps the shell floating", || {
            Ok(
                self.sample(x + 150, y + 30)? == FLOAT_EDGE
                    && self.sample(x + 90, y)? != FLOAT_EDGE,
            )
        })?;
        self.screenshot("moved-from-body.png")?;

        let anchor = x + 60 + 46;
        let top = y + 30;
        let base = self.sample(60, 237)?;
        self.pointer(anchor, top + 14)?;
        display.press()?;
        self.pointer(anchor, top + 24)?;
        self.pointer(width / 2, 38)?;
        fixture::until("a floating title previews docking above the target", || {
            Ok(self.sample(60, 237)? != base && self.sample(x + 150, top)? != FLOAT_EDGE)
        })?;
        self.screenshot("dock-above-preview.png")?;

        display.release()?;
        fixture::until("the floating frame disappears after docking", || {
            Ok(self.sample(x + 150, top)? != FLOAT_EDGE)
        })?;

        let docked = rig.resized_shell("docked-title", Some(second.size))?;
        ensure!(docked.pid == second.pid && docked.size == expected);
        self.check(110, 120, "docked-above", second.pid)?;
        self.check(110, self.area.height - 90, "docked-below", first)?;
        self.screenshot("docked-from-title.png")?;

        Ok(())
    }

    fn float_and_resize(&self, split: &ShellGeometry, hosted: bool) -> Result<()> {
        let rig = &self.rig;
        let display = &rig.display;
        let width = self.area.width;
        let height = self.area.height;

        rig.palette("Float or dock pane")?;
        let (left, top) = (width / 5, height / 7);
        let has_floating_edge = |x, y| Ok(self.sample(x, y)? == FLOAT_EDGE);
        fixture::until("the selected floating pane is visible", || {
            has_floating_edge(left + 90, top)
        })?;

        let overlay = rig.resized_shell("floating", Some(split.size))?;
        ensure!(
            overlay.pid == split.pid
                && overlay.size.columns > split.size.columns
                && overlay.size.rows < split.size.rows,
            "hosted={hosted}, split {split:?}, floating {overlay:?}"
        );
        self.screenshot("floating-before-move.png")?;

        let pixels = self.pixels()?;
        let background = [0x17, 0x17, 0x17];
        let right = left + width * 3 / 5;
        let bottom = top + height * 2 / 3;
        ensure!(
            pixels.get_pixel(u32::midpoint(left, right), top + 4).0 == background
                && pixels.get_pixel(right - 11, bottom - 11).0 == background,
            "The floating header and resize handle must blend into the pane"
        );

        self.pointer(left + 210, top + 12)?;
        display.press()?;
        self.pointer(left + 250, top + 42)?;
        display.release()?;
        fixture::until("the floating pane moves to its release position", || {
            has_floating_edge(left + 90, top + 30)
        })?;
        self.screenshot("floating-after-move.png")?;

        let (right, bottom) = (right + 40, bottom + 30);
        self.pointer(right - 8, bottom - 8)?;
        display.press()?;
        self.pointer(right + 52, bottom + 12)?;
        display.release()?;
        fixture::until("the floating pane reaches its resized bounds", || {
            has_floating_edge(right + 59, top + 120)
        })?;

        let resized = rig.resized_shell("resized", Some(overlay.size))?;
        ensure!(
            resized.pid == split.pid && resized.size.columns > overlay.size.columns,
            "overlay before resize {overlay:?}, afterward {resized:?}"
        );

        let (x, y) = (left + 40, top + 30);
        let corner = || -> Result<()> {
            self.pointer(x + 6, y + 6)?;
            display.press()?;
            self.pointer(x - 54, y - 34)?;
            fixture::until("the top left corner resizes before release", || {
                let frame = self.pixels()?;
                let edge = |x, y| frame.get_pixel(x, y).0 == FLOAT_EDGE;
                Ok(edge(x + 90, y - 40) && edge(x - 60, y + 90) && edge(right + 59, top + 120))
            })
        };

        corner()?;
        display.keys(&["Escape"])?;
        display.release()?;
        fixture::until("Escape restores the original corner", || {
            Ok(has_floating_edge(x + 90, y)? && !has_floating_edge(x - 60, y + 90)?)
        })?;

        corner()?;
        display.release()?;
        let expanded = rig.resized_shell("expanded", Some(resized.size))?;
        ensure!(
            expanded.pid == split.pid
                && expanded.size.columns > resized.size.columns
                && expanded.size.rows > resized.size.rows
        );

        if hosted {
            fixture::until("the host saves the floating origin and size", || {
                Ok(rig.host_tabs()?.iter().any(|entry| {
                    entry.layout.floating.iter().any(|group| {
                        let b = group.bounds;
                        u32::from(b.x) == x - 60
                            && u32::from(b.y) == y - 40
                            && u32::from(b.x) + u32::from(b.width) == right + 60
                            && u32::from(b.y) + u32::from(b.height) == bottom + 20
                    })
                }))
            })?;
        }

        rig.palette("Float or dock pane")?;
        fixture::until("the resized floating pane has docked", || {
            Ok(!has_floating_edge(right + 59, top + 120)?)
        })?;
        let docked = rig.resized_shell("docked", Some(expanded.size))?;
        ensure!(
            &docked == split,
            "docking restores the original shell and split size"
        );

        Ok(())
    }

    fn drop_on_tab(&self, hosted: bool) -> Result<()> {
        let rig = &self.rig;
        let window = self.window;
        let drop_y = fixture::wait("destination tab is visible", WAIT, || {
            if hosted {
                Ok(rig.sidebar_tabs::<3>(window, 1)?.map(|tabs| tabs[2]))
            } else {
                Ok(rig.sidebar_tabs::<2>(window, 0)?.map(|tabs| tabs[1]))
            }
        })?;

        let rect = rig.display.geometry(window)?;
        rig.display.move_pointer_in(rect, SIDEBAR + 18, 17)?;
        rig.display.press()?;
        thread::sleep(Duration::from_millis(60));
        rig.display.move_pointer_in(rect, SIDEBAR + 4, 30)?;
        thread::sleep(Duration::from_millis(60));
        rig.display.move_pointer_in(rect, 101, drop_y)?;
        rig.display.move_pointer_in(rect, 100, drop_y)?;

        fixture::until(
            "eligible destination tab is highlighted before the drop",
            || {
                let pixels = rig.pixels(window)?;
                Ok((drop_y - 6..drop_y + 6)
                    .any(|y| (63..75).any(|x| pixels.get_pixel(x, y).0 == [0x39, 0x39, 0x39])))
            },
        )?;
        rig.screenshot(
            Some(window),
            if hosted {
                "hosted-pane-drop.png"
            } else {
                "local-pane-drop.png"
            },
        )?;
        rig.display.release()?;

        Ok(())
    }
}

pub(super) fn move_between_tabs(hosted: bool) -> Result<()> {
    let grid = Grid::open(hosted)?;
    let rig = &grid.rig;
    let source_tab = if hosted { "alt+2" } else { "alt+1" };
    let original = rig.pane_shell("the source shell accepts input")?;

    rig.display.keys(&["alt+t"])?;
    let destination = rig.pane_shell("the destination shell accepts input")?;
    assert_ne!(original.pid, destination.pid);

    rig.display.keys(&[source_tab])?;
    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("split")?;
    assert_ne!(original.pid, split.pid);

    if hosted {
        fixture::until("the host records both panes in the source tab", || {
            Ok(rig.host_tabs()?.iter().any(|entry| {
                let panes = &entry.layout.blocks;
                panes.len() == 2 && panes.contains(&original.block)
            }))
        })?;
    }

    grid.float_and_resize(&split, hosted)?;
    grid.drop_on_tab(hosted)?;

    if hosted {
        fixture::until("the host places the pane in the destination tab", || {
            Ok(rig.host_tabs()?.iter().any(|entry| {
                let panes = &entry.layout.blocks;
                panes.len() == 2
                    && panes.contains(&original.block)
                    && panes.contains(&destination.block)
            }))
        })?;
    }

    assert_eq!(
        rig.pane_shell("the moved pane is active in its new tab")?,
        original
    );
    if hosted {
        grid.screenshot("hosted-move-destination.png")?;
    }

    rig.display.keys(&[source_tab])?;
    rig.expect_shell(split.pid, "the source tab keeps the other pane")?;
    if hosted {
        grid.screenshot("hosted-move-source.png")?;
    }

    Ok(())
}
