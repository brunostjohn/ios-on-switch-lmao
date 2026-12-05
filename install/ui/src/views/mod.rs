// SPDX-License-Identifier: GPL-3.0-or-later
mod card;
mod chrome;
mod confirm;
mod console;
mod log_console;
mod progress;
mod setup;
mod size;

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement, Render, RenderImage,
    ScrollHandle, Styled, Subscription, Task, Window, div, px, size,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::slider::{SliderEvent, SliderState};
use switch_session::{GIB, HardmodStatus, Mode, SessionCommand, SessionSnapshot, SwitchModel, WizardStep};

#[cfg(feature = "mock")]
use switch_session::DemoScenario;

use crate::disk_watch::WakeSignal;
use crate::driver::SessionDriver;
use crate::theme::{Palette, apply_installer_theme};
use crate::{WINDOW_MAX_HEIGHT, WINDOW_MAX_WIDTH, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

pub(crate) struct InstallerApp {
    driver: SessionDriver,
    pub(crate) snapshot: SessionSnapshot,
    pub(crate) remote_disconnected: bool,
    brand_mark: Arc<RenderImage>,
    pub(crate) dark: bool,
    #[cfg(feature = "mock")]
    pub(crate) show_simulation_controls: bool,
    confirm_input: Entity<InputState>,
    size_slider: Entity<SliderState>,
    slider_bounds: (f32, f32),
    syncing_widgets: bool,
    log_scroll: ScrollHandle,
    last_log_count: usize,
    pub(crate) log_copied: bool,
    _confirm_sub: Subscription,
    _slider_sub: Subscription,
    _bounds_sub: Subscription,
    _session_task: Task<()>,
    _disk_watcher: Option<switch_disk::Watcher>,
    _disk_watch_task: Option<Task<()>>,
}

impl InstallerApp {
    pub(crate) fn new(driver: SessionDriver, wake: WakeSignal, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let brand_mark = cx
            .svg_renderer()
            .render_single_frame(include_bytes!("../../../../.github/logo.svg"), 1.0)
            .expect("render bundled project mark");
        window.set_window_title("Switch iPadOS Installer");
        let dark = true;
        apply_installer_theme(dark, cx);

        let snapshot = driver.snapshot();
        let remote_disconnected = driver.is_disconnected();
        let initial_confirm = snapshot.confirm_text.clone();
        let last_log_count = snapshot.run.as_ref().map_or(0, |r| r.logs.len());

        let confirm_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Enter device name");
            if !initial_confirm.is_empty() {
                input.set_value(initial_confirm, window, cx);
            }
            input
        });
        let confirm_sub = cx.subscribe_in(&confirm_input, window, |this, input, event: &InputEvent, _, cx| {
            if this.syncing_widgets {
                return;
            }
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                if text != this.snapshot.confirm_text {
                    this.snapshot.confirm_text = text.clone();
                    if let Some(next) = this.driver.dispatch(SessionCommand::SetConfirmText { text }) {
                        this.snapshot = next;
                    }
                    cx.notify();
                }
            }
        });

        let (size_slider, slider_bounds, slider_sub) = build_size_slider(&snapshot, window, cx);
        let bounds_sub = cx.observe_window_bounds(window, |_, window, cx| {
            if window.is_fullscreen() {
                return;
            }
            let current = window.viewport_size();
            let clamped_w = current.width.clamp(px(WINDOW_MIN_WIDTH), px(WINDOW_MAX_WIDTH));
            let clamped_h = current.height.clamp(px(WINDOW_MIN_HEIGHT), px(WINDOW_MAX_HEIGHT));
            if (current.width - clamped_w).abs() > px(0.5) || (current.height - clamped_h).abs() > px(0.5) {
                window.defer(cx, move |window, _| {
                    window.resize(size(clamped_w, clamped_h));
                });
            }
        });

        let session_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                wake.wait().await;
                let alive = this
                    .update_in(cx, |app, window, cx| {
                        let next = app.driver.snapshot();
                        let disconnected = app.driver.is_disconnected();
                        app.apply_snapshot(next, disconnected, window, cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });

        let (disk_watcher, disk_watch_task) = if driver.is_local() && !snapshot.mock {
            let disk_wake = WakeSignal::default();
            let disk_signal = disk_wake.clone();
            let watcher = switch_disk::watch(move |_| {
                disk_signal.notify();
            })
            .ok();
            let task = cx.spawn(async move |this, cx| {
                loop {
                    disk_wake.wait().await;
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    let alive = this
                        .update(cx, |app, _| {
                            let _ = app.driver.dispatch(SessionCommand::RefreshCards);
                            let _ = app.driver.dispatch(SessionCommand::RefreshHostSpace);
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            });
            (watcher, Some(task))
        } else {
            (None, None)
        };

        Self {
            driver,
            snapshot,
            remote_disconnected,
            brand_mark,
            dark,
            #[cfg(feature = "mock")]
            show_simulation_controls: false,
            confirm_input,
            size_slider,
            slider_bounds,
            syncing_widgets: false,
            log_scroll: ScrollHandle::new(),
            last_log_count,
            log_copied: false,
            _confirm_sub: confirm_sub,
            _slider_sub: slider_sub,
            _bounds_sub: bounds_sub,
            _session_task: session_task,
            _disk_watcher: disk_watcher,
            _disk_watch_task: disk_watch_task,
        }
    }

    pub(crate) fn dispatch(&mut self, cmd: SessionCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.driver.dispatch(cmd) {
            let disconnected = self.driver.is_disconnected();
            self.apply_snapshot(next, disconnected, window, cx);
        }
    }

    fn apply_snapshot(
        &mut self,
        next: SessionSnapshot,
        disconnected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_step = self.snapshot.step;
        let prev_card = self.snapshot.selected_card_id.clone();
        let prev_log_count = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        let next_log_count = next.run.as_ref().map_or(0, |r| r.logs.len());

        self.snapshot = next;
        self.remote_disconnected = disconnected;

        let context_changed = self.snapshot.step != prev_step || self.snapshot.selected_card_id != prev_card;
        if context_changed || !self.driver.has_pending_confirm_edits() {
            self.sync_confirm_input(window, cx);
        }
        self.sync_size_slider(window, cx);

        if (self.snapshot.step == WizardStep::Progress && prev_step != WizardStep::Progress)
            || next_log_count < prev_log_count
        {
            self.reset_log_view();
        } else {
            self.follow_new_logs();
        }
        cx.notify();
    }

    fn sync_confirm_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.confirm_input.read(cx).value();
        if current.as_str() != self.snapshot.confirm_text.as_str() {
            self.syncing_widgets = true;
            let target = self.snapshot.confirm_text.clone();
            self.confirm_input.update(cx, |input, cx| {
                input.set_value(target, window, cx);
            });
            self.syncing_widgets = false;
        }
    }

    fn sync_size_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = slider_bounds_for(&self.snapshot);
        if (bounds.0 - self.slider_bounds.0).abs() > 0.01 || (bounds.1 - self.slider_bounds.1).abs() > 0.01 {
            let (slider, new_bounds, sub) = build_size_slider(&self.snapshot, window, cx);
            self.size_slider = slider;
            self.slider_bounds = new_bounds;
            self._slider_sub = sub;
            return;
        }
        let target_gib = ((self.snapshot.ios_size_bytes as f64 / GIB as f64) as f32).clamp(bounds.0, bounds.1);
        let current_gib = self.size_slider.read(cx).value().start();
        if (current_gib - target_gib).abs() > 0.01 {
            self.syncing_widgets = true;
            self.size_slider.update(cx, |s, cx| s.set_value(target_gib, window, cx));
            self.syncing_widgets = false;
        }
    }

    pub(crate) fn select_model(&mut self, model: SwitchModel, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SelectModel { model }, window, cx);
    }

    pub(crate) fn select_hardmod(&mut self, status: HardmodStatus, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SelectHardmod { status }, window, cx);
    }

    pub(crate) fn dismiss_rejection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::DismissRejection, window, cx);
    }

    pub(crate) fn select_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SelectMode { mode }, window, cx);
    }

    pub(crate) fn select_build(&mut self, build_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SelectBuild { build_id }, window, cx);
    }

    pub(crate) fn select_card(&mut self, card_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(
            SessionCommand::SelectCard {
                card_id: card_id.to_owned(),
            },
            window,
            cx,
        );
    }

    pub(crate) fn choose_resume_journal(&mut self, card_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(
            SessionCommand::ChooseResumeJournal {
                card_id: card_id.to_owned(),
            },
            window,
            cx,
        );
    }

    pub(crate) fn set_ios_size(&mut self, bytes: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SetIosSize { bytes }, window, cx);
    }

    pub(crate) fn adjust_ios_size(&mut self, delta_bytes: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::AdjustIosSize { delta_bytes }, window, cx);
    }

    pub(crate) fn refresh_host_space(&mut self) {
        let _ = self.driver.dispatch(SessionCommand::RefreshHostSpace);
    }

    pub(crate) fn jump_to_step(&mut self, step: WizardStep, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::JumpToStep { step }, window, cx);
    }

    pub(crate) fn prev_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::PrevStep, window, cx);
    }

    #[cfg(feature = "mock")]
    pub(crate) fn set_scenario(&mut self, scenario: DemoScenario, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::SetScenario { scenario }, window, cx);
    }

    #[cfg(feature = "mock")]
    pub(crate) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.dark = !self.dark;
        apply_installer_theme(self.dark, cx);
        cx.notify();
    }

    pub(crate) fn copy_logs(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.snapshot.run.as_ref() {
            let text = run
                .logs
                .iter()
                .map(|entry| entry.message.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.log_copied = true;
            cx.notify();
        }
    }

    pub(crate) fn advance_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prev = self.snapshot.step;
        self.dispatch(SessionCommand::NextStep, window, cx);
        if matches!(self.snapshot.step, WizardStep::Setup | WizardStep::Confirm) && self.snapshot.step != prev {
            self.refresh_host_space();
        }
    }

    pub(crate) fn retry_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::RetryInstall, window, cx);
    }

    pub(crate) fn cancel_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::CancelInstall, window, cx);
    }

    pub(crate) fn restart_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(SessionCommand::Restart, window, cx);
    }

    fn reset_log_view(&mut self) {
        self.last_log_count = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        self.log_copied = false;
        self.log_scroll.scroll_to_bottom();
    }

    fn follow_new_logs(&mut self) {
        let count = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        if count > self.last_log_count {
            self.last_log_count = count;
            self.log_copied = false;
            let max_y = self.log_scroll.max_offset().y;
            let off_y = -self.log_scroll.offset().y;
            if max_y <= px(4.0) || (max_y - off_y) <= px(44.0) {
                self.log_scroll.scroll_to_bottom();
            }
        }
    }
}

impl Render for InstallerApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_mode(self.dark);
        let step = self.snapshot.step;

        let step_header = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .pb(px(4.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .whitespace_normal()
                    .text_size(px(26.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .child(step.title()),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(p.ink_2)
                    .child(step.subtitle()),
            );

        let content_area = if step == WizardStep::Progress {
            let body = progress::render_progress(&self.snapshot, &self.log_scroll, self.log_copied, &p, cx);
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .max_w(px(972.0))
                        .mx_auto()
                        .px(px(28.0))
                        .py(px(20.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(step_header)
                        .child(body),
                )
                .into_any_element()
        } else {
            let body = match step {
                WizardStep::Model => console::render_model_step(&self.snapshot, &p, cx).into_any_element(),
                WizardStep::Hardmod => console::render_hardmod_step(&self.snapshot, &p, cx).into_any_element(),
                WizardStep::Card => card::render_card_picker(&self.snapshot, &p, cx).into_any_element(),
                WizardStep::Setup => setup::render_setup(&self.snapshot, &p, cx).into_any_element(),
                WizardStep::Size => {
                    size::render_size_config(&self.snapshot, &self.size_slider, &p, cx).into_any_element()
                }
                WizardStep::Confirm => {
                    confirm::render_confirm(&self.snapshot, &self.confirm_input, &p, cx).into_any_element()
                }
                WizardStep::Progress => unreachable!(),
            };
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w(px(972.0))
                        .mx_auto()
                        .px(px(28.0))
                        .py(px(20.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(step_header)
                        .child(body),
                )
                .into_any_element()
        };

        let main_pane = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(content_area)
            .child(chrome::render_footer(self, &p, cx));

        div()
            .size_full()
            .bg(p.paper)
            .text_color(p.ink)
            .flex()
            .flex_col()
            .child(chrome::render_header(self, &p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(chrome::render_sidebar(self, &p, cx))
                    .child(main_pane),
            )
    }
}

fn slider_bounds_for(snapshot: &SessionSnapshot) -> (f32, f32) {
    snapshot
        .selected_card()
        .and_then(|c| c.size_constraints.as_ref())
        .map_or((16.0_f32, 256.0_f32), |c| {
            let min = (c.min_bytes / GIB).max(1);
            let max = (c.max_bytes / GIB).max(min);
            (min as f32, max as f32)
        })
}

fn build_size_slider(
    snapshot: &SessionSnapshot,
    window: &mut Window,
    cx: &mut Context<InstallerApp>,
) -> (Entity<SliderState>, (f32, f32), Subscription) {
    let (min_gib, max_gib) = slider_bounds_for(snapshot);
    let current_gib = ((snapshot.ios_size_bytes as f64 / GIB as f64) as f32).clamp(min_gib, max_gib);

    let slider = cx.new(|_| {
        SliderState::new()
            .min(min_gib)
            .max(max_gib)
            .step(1.0)
            .default_value(current_gib)
    });
    let sub = cx.subscribe_in(&slider, window, |this, _, event: &SliderEvent, window, cx| {
        if this.syncing_widgets {
            return;
        }
        let (SliderEvent::Change(val) | SliderEvent::Release(val)) = event;
        let bytes = (val.start().round().max(1.0) as u64).saturating_mul(GIB);
        if bytes != this.snapshot.ios_size_bytes {
            this.dispatch(SessionCommand::SetIosSize { bytes }, window, cx);
        }
    });
    (slider, (min_gib, max_gib), sub)
}
