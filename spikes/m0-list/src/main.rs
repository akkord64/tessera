//! M0 spike: window on Metal, 1,000,000-row virtualized list, frame-time counter.
//! Set M0_FLING=1 to script a continuous scroll; per-second stats go to stderr.
use gpui::{
    div, prelude::*, px, rgb, size, uniform_list, App, Bounds, Context, ScrollStrategy,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions,
};
use std::time::Instant;

const ROWS: usize = 1_000_000;

struct Root {
    last: Instant,
    frame_ms: f32,
    scroll: UniformListScrollHandle,
    pos: usize,
    frames: u32,
    window_start: Instant,
    worst_ms: f32,
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.frames == 0 && self.pos == 0 {
            eprintln!("first render, window {:?}", window.bounds());
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32() * 1000.0;
        self.last = now;
        self.frame_ms = self.frame_ms * 0.9 + dt * 0.1;

        // Scripted fling so the frame timer measures real list work.
        if std::env::var_os("M0_FLING").is_some() {
            self.pos = (self.pos + 700) % ROWS;
            self.scroll.scroll_to_item(self.pos, ScrollStrategy::Top);
        }
        self.frames += 1;
        self.worst_ms = self.worst_ms.max(dt);
        if now.duration_since(self.window_start).as_secs_f32() >= 1.0 {
            eprintln!(
                "fps {}  avg {:.2} ms  worst {:.1} ms",
                self.frames,
                1000.0 / self.frames as f32,
                self.worst_ms
            );
            self.frames = 0;
            self.worst_ms = 0.0;
            self.window_start = now;
        }
        window.request_animation_frame();

        div()
            .size_full()
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .flex()
            .flex_col()
            .child(div().p_2().child(format!(
                "{ROWS} rows · {:.2} ms/frame · {:.0} fps",
                self.frame_ms,
                1000.0 / self.frame_ms.max(0.01)
            )))
            .child(
                uniform_list(
                    "rows",
                    ROWS,
                    cx.processor(|_, range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|i| {
                                div()
                                    .h(px(24.))
                                    .px_2()
                                    .child(format!("file-{i:07}.txt"))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
            )
    }
}

fn main() {
    eprintln!("m0-list starting");
    gpui_platform::application().run(|cx: &mut App| {
        eprintln!("app running, opening window");
        let bounds = Bounds::centered(None, size(px(900.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Root {
                    last: Instant::now(),
                    frame_ms: 8.3,
                    scroll: UniformListScrollHandle::new(),
                    pos: 0,
                    frames: 0,
                    window_start: Instant::now(),
                    worst_ms: 0.0,
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
