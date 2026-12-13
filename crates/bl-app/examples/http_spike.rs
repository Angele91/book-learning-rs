//! M0 spike 2: real HTTP requests from a gpui window without blocking it.
//!
//! gpui runs its own executors and reqwest needs tokio. The bridge tried here:
//! one tokio runtime on its own worker threads, owned next to the HTTP client;
//! each request runs there and hands its result back over a `futures` oneshot,
//! which gpui's foreground task awaits. Nothing tokio-shaped crosses into gpui.
//!
//! What it shows: a bar animated every frame, the worst gap between two frames
//! while requests are in flight, and the result of each request. Every 5 s it
//! fires four POSTs at the Anthropic API with no key (answered 401: real DNS,
//! TLS and HTTP/2 to the real host, no account data sent) plus one job that
//! sleeps 3 s on the tokio side.
//!
//! Run: `cargo run -p bl-app --example http_spike --release`

use std::{
    future::Future,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, relative, rgb,
    size,
};
use gpui_platform::application;

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const ROUND_EVERY: Duration = Duration::from_secs(5);
const PARALLEL: usize = 4;

/// The bridge: a tokio runtime and a client that lives on it.
struct Net {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
}

impl Net {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("bl-net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let client = runtime.block_on(async {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("http client")
        });
        Self { runtime, client }
    }

    /// Runs `work` on tokio and returns a future any executor can await.
    fn run<T, F>(&self, work: F) -> impl Future<Output = Option<T>> + use<T, F>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(work.await);
        });
        async move { rx.await.ok() }
    }

    fn probe(&self) -> impl Future<Output = Option<String>> + use<> {
        let client = self.client.clone();
        self.run(async move {
            let started = Instant::now();
            let response = client
                .post(ENDPOINT)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await;
            match response {
                Ok(r) => {
                    let status = r.status().as_u16();
                    let version = format!("{:?}", r.version());
                    let bytes = r.bytes().await.map_or(0, |b| b.len());
                    format!(
                        "{status} {version} · {bytes} B · {} ms",
                        started.elapsed().as_millis()
                    )
                }
                Err(e) => format!("error: {e}"),
            }
        })
    }

    fn slow(&self) -> impl Future<Output = Option<String>> + use<> {
        self.run(async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            "slow job done after 3 s".to_string()
        })
    }
}

struct HttpSpike {
    net: Net,
    started: Instant,
    last_frame: Option<Instant>,
    frames: u64,
    in_flight: usize,
    /// Worst gap between two frames while anything was in flight.
    worst_gap_busy: Duration,
    /// Worst gap while idle, as the yardstick.
    worst_gap_idle: Duration,
    log: Vec<String>,
    rounds: u32,
}

impl HttpSpike {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(jobs) = this.update(cx, |this, cx| {
                    this.rounds += 1;
                    this.in_flight += PARALLEL + 1;
                    cx.notify();
                    let mut jobs: Vec<_> = (0..PARALLEL)
                        .map(|_| futures::future::Either::Left(this.net.probe()))
                        .collect();
                    jobs.push(futures::future::Either::Right(this.net.slow()));
                    jobs
                }) else {
                    return;
                };
                for job in jobs {
                    let this = this.clone();
                    cx.spawn(async move |cx| {
                        let result = job.await.unwrap_or_else(|| "dropped".into());
                        let _ = this.update(cx, |this, cx| {
                            this.in_flight -= 1;
                            this.log.push(result);
                            let keep = 12;
                            if this.log.len() > keep {
                                this.log.drain(..this.log.len() - keep);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                cx.background_executor().timer(ROUND_EVERY).await;
            }
        })
        .detach();

        Self {
            net: Net::new(),
            started: Instant::now(),
            last_frame: None,
            frames: 0,
            in_flight: 0,
            worst_gap_busy: Duration::ZERO,
            worst_gap_idle: Duration::ZERO,
            log: Vec::new(),
            rounds: 0,
        }
    }
}

impl Render for HttpSpike {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if let Some(last) = self.last_frame {
            let gap = now - last;
            // Skip the first second: window creation and shader compilation.
            if now - self.started > Duration::from_secs(1) {
                let worst = if self.in_flight > 0 {
                    &mut self.worst_gap_busy
                } else {
                    &mut self.worst_gap_idle
                };
                *worst = (*worst).max(gap);
            }
        }
        self.last_frame = Some(now);
        self.frames += 1;
        window.request_animation_frame();

        let t = (now - self.started).as_secs_f32();
        let phase = (t * 0.8).fract();
        let elapsed = (now - self.started).as_secs_f32().max(0.001);

        div()
            .size_full()
            .bg(rgb(0x1b1b1d))
            .text_color(rgb(0xe8e4da))
            .p(px(32.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(20.)).child("HTTP desde gpui, sin bloquear"))
            .child(
                div()
                    .w_full()
                    .h(px(10.))
                    .bg(rgb(0x2a2a2e))
                    .child(div().w(relative(phase)).h_full().bg(rgb(0x6b8cc7))),
            )
            .child(format!(
                "frames: {} · media {:.0} fps · en vuelo: {} · rondas: {}",
                self.frames,
                self.frames as f32 / elapsed,
                self.in_flight,
                self.rounds
            ))
            .child(format!(
                "peor hueco entre frames · con peticiones: {:.1} ms · sin: {:.1} ms",
                self.worst_gap_busy.as_secs_f64() * 1000.0,
                self.worst_gap_idle.as_secs_f64() * 1000.0
            ))
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(13.))
                    .text_color(rgb(0x9a968d))
                    .flex()
                    .flex_col()
                    .children(self.log.iter().map(|line| div().child(line.clone()))),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(640.), px(480.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(HttpSpike::new),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
