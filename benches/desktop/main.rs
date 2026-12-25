//! Render the real desktop on GPUI's threaded headless platform.
//!
//! The 240 Hz budget classifies work. GPUI does not pace or scan out these frames.

mod fixture;
mod frame;
mod session;
mod stream;

use gpui::BenchAppContext;
use gpui::private::criterion;
use std::time::Duration;

#[gpui::bench(inputs = frame::CASES, input_name = "update", group = "Kade", fps = 240)]
fn update(case: &frame::Case, cx: &mut BenchAppContext) {
    fixture::prepare(cx);
    frame::measure(*case, cx);
}

#[gpui::bench(inputs = session::CASES, input_name = "session", group = "Kade", fps = 240)]
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "GPUI calls the benchmark with Criterion's borrowed input"
)]
fn interaction(case: &session::Case, cx: &mut BenchAppContext) {
    fixture::prepare(cx);
    session::measure(*case, cx);
}

#[gpui::bench(inputs = stream::CASES, input_name = "stream", group = "Kade", fps = 240)]
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "GPUI calls the benchmark with Criterion's borrowed input"
)]
fn stream_input(case: &stream::Case, cx: &mut BenchAppContext) {
    fixture::prepare(cx);
    stream::measure(*case, cx);
}

gpui::bench_group! {
    name = desktop;
    config = criterion::Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4))
        .without_plots();
    targets = update, interaction, stream_input
}
gpui::bench_main!(desktop);
