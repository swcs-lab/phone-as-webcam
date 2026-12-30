//! The `phone-as-webcam` nsh application tree.
//!
//! Layout: a 16:9 GPU preview column on the left (header, preview, session
//! status, live stats, activity log) and a scrollable sidebar on the right
//! (connection, formats, cameras, controls, virtual-camera output). A
//! passcode modal overlays the window when a reconnect needs a passcode.

use std::{
    sync::Arc,
    time::Duration,
};

use nsh_base::theme;
use nsh_core::{
    color::rgb,
    desktop::{
        QuitMode,
        WindowAttributes,
    },
    element::desktop::{
        self,
        window as app_window,
    },
    prelude::*,
    KeyCapture,
};
use nsh_gpu::GpuViewExt;
use phone_as_webcam_host::BatteryLevel;

use crate::{
    backend::{
        Backend,
        PreviewSlot,
    },
    controller::Ui,
    model::{
        audio_choice_label,
        last_button_line,
        phase_label,
        placeholder_hint,
        placeholder_title,
        selected_line,
        status_headline,
        BatteryDisplay,
        APP_TITLE,
        PREVIEW_H,
        PREVIEW_W,
    },
    panels::{
        build_pairing_modal,
        build_passcode_modal,
        build_settings_drawer,
        build_sidebar,
    },
    renderer::Nv12Renderer,
    shell::{
        tray_model,
        ShellAction,
        TrayEntry,
    },
    widgets::{
        action_button,
        phase_color,
    },
};

/// P.A.W. horizontal lockup rendered from `brand/logo/phone-as-webcam-horizontal-color.svg`
/// as raw RGBA (480x120) by `brand/work/build_app_assets.py`.
const LOGO_W: u32 = 480;
const LOGO_H: u32 = 120;
const LOGO_RGBA: &[u8] = include_bytes!("../assets/brand-horizontal.rgba");
/// Paw-simple tray icon (64x64 raw RGBA) from `brand/icon/app-icon-paw.svg`.
const TRAY_W: u32 = 64;
const TRAY_H: u32 = 64;
const TRAY_RGBA: &[u8] = include_bytes!("../assets/tray-paw.rgba");
const BRAND_TAGLINE: &str = "Nothing in between.";

/// Root nsh component: owns the session backend and registers the ticker,
/// tray icon and quit cleanup.
#[component]
pub fn App() -> impl IntoElement {
    let backend = Backend::new();
    let preview_slot = backend.preview_slot();
    let ui = Ui::new(backend);

    // Demand-driven ticker: polls the session at ~30 Hz only while a session
    // or a displayed preview is active. `Ui::poll` bumps the GPU view's `tick`
    // prop only when a new preview frame arrived or the preview was cleared,
    // so the GPU view is not redrawn while idle or waiting for frames.
    let ui_tick = ui.clone();
    set_interval(Duration::from_millis(33), move || {
        if ui_tick.should_tick() {
            ui_tick.poll();
        }
    });

    // FR-008: the app stays alive when its window hides/closes to tray; only
    // an explicit Quit ends the process.
    desktop::set_quit_mode(QuitMode::Explicit);

    // Tray icon with live tooltip and state-aware menu (Show/Hide, Start/Stop,
    // Mute/Unmute, saved devices, Quit), routed through the same controller.
    let ui_tray = ui.clone();
    let tray_hotkeys = computed(move || ui_tray.shell.get().hotkeys);
    effect(move || {
        let state = ui_tray.shell_state();
        let hotkeys = tray_hotkeys.get();
        let model = tray_model(&state, &hotkeys);
        let ui_menu = ui_tray.clone();
        let ui_click = ui_tray.clone();
        desktop::set_tray(
            desktop::tray()
                .icon(nsh_core::element::ImageSrc::rgba(
                    TRAY_W,
                    TRAY_H,
                    TRAY_RGBA.to_vec(),
                ))
                .tooltip(model.tooltip)
                .menu(tray_menu_items(model.entries, &ui_menu))
                .on_click(move |_| {
                    ui_click.dispatch_shell_action(ShellAction::ToggleWindow);
                }),
        );
    });

    // Global hotkeys: re-register whenever bindings change or capture starts
    // (capture unregisters all so the shortcut being configured does not fire).
    let ui_hotkeys = ui.clone();
    let hotkey_bindings = computed(move || ui_hotkeys.shell.get().hotkeys);
    effect(move || {
        let capturing = ui_hotkeys.capture_hotkey.get().is_some();
        let bindings = hotkey_bindings.get();
        desktop::unregister_all_global_shortcuts();
        if capturing {
            return;
        }
        for (action, keystroke) in bindings.entries() {
            let ui_handler = ui_hotkeys.clone();
            let answer = desktop::register_global_shortcut(keystroke, move || {
                ui_handler.dispatch_hotkey(action);
            });
            let ui_result = ui_hotkeys.clone();
            let keystroke_result = keystroke.to_owned();
            spawn(async move {
                let registered = answer.await;
                ui_result.record_hotkey_registration(action, &keystroke_result, registered);
            });
        }
    });

    // A second launch forwards to this instance and fires reopen: bring the
    // existing window forward instead of spawning another tray icon/session.
    let ui_reopen = ui.clone();
    desktop::on_reopen(move || ui_reopen.handle_reopen());

    // Clean shutdown on every quit path (tray/window Quit, system quit):
    // stop the session and release hotkeys/tray.
    let ui_quit = ui.clone();
    desktop::on_app_quit(move || {
        // `shutdown` is synchronous and idempotent, so call it in place and
        // return an already-ready future instead of cloning a handle per call.
        ui_quit.shutdown();
        std::future::ready(())
    });

    let ui_build = ui.clone();
    let ui_content = ui;
    let ui_close = ui_build.clone();
    let slot_build = preview_slot;
    let content = move || {
        ui_content.attach_window(desktop::current_window());
        build_root(ui_build.clone(), Arc::clone(&slot_build))
    };
    let mut attributes = WindowAttributes::default();
    attributes.close_on_press = Some(false);
    app_window()
        .id("main")
        .title(APP_TITLE)
        .attributes(attributes)
        .on_close_press(move |_| ui_close.handle_close_request())
        .content(content)
}

fn tray_menu_items(entries: Vec<TrayEntry>, ui: &Ui) -> Vec<desktop::MenuItem> {
    entries
        .into_iter()
        .map(|entry| match entry {
            TrayEntry::Status(text) => desktop::MenuItem::new(text).disabled(true),
            TrayEntry::Separator => desktop::MenuItem::separator(),
            TrayEntry::Action {
                label,
                action,
                enabled,
                shortcut,
            } => {
                let ui = ui.clone();
                let mut item = desktop::MenuItem::new(label)
                    .disabled(!enabled)
                    .on_select(move || ui.dispatch_shell_action(action.clone()));
                if let Some(shortcut) = shortcut {
                    item = item.shortcut(&shortcut);
                }
                item
            }
            TrayEntry::Submenu {
                label,
                enabled,
                entries,
            } => desktop::MenuItem::submenu(label, tray_menu_items(entries, ui)).disabled(!enabled),
        })
        .collect()
}

fn build_root(ui: Ui, slot: Arc<PreviewSlot>) -> View {
    let ui_cond = ui.clone();
    let ui_modal = ui.clone();
    let ui_pair_cond = ui.clone();
    let ui_pair_modal = ui.clone();
    let ui_settings_cond = ui.clone();
    let ui_settings_drawer = ui.clone();
    let ui_capture_cond = ui.clone();
    let ui_capture_modal = ui.clone();
    let capture_ref = element_ref();
    let ui_focus = ui.clone();
    effect(move || {
        if ui_focus.capture_hotkey.get().is_some() {
            capture_ref.focus();
        }
    });
    view()
        .size_full()
        .relative()
        .flex_col()
        .overflow_hidden()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(
            view()
                .flex_row()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(12.0))
                .p(px(12.0))
                .child(build_left_column(&ui, slot))
                .child(build_sidebar(&ui)),
        )
        .child(when(
            move || ui_pair_cond.pairing_open.get(),
            move || build_pairing_modal(&ui_pair_modal),
        ))
        .child(when(
            move || ui_cond.passcode_prompt.get(),
            move || build_passcode_modal(&ui_modal),
        ))
        .child(when(
            move || ui_settings_cond.settings_open.get(),
            move || build_settings_drawer(&ui_settings_drawer),
        ))
        .child(when(
            move || ui_capture_cond.capture_hotkey.get().is_some(),
            move || build_hotkey_capture_overlay(&ui_capture_modal, capture_ref),
        ))
}

fn build_hotkey_capture_overlay(ui: &Ui, capture_ref: nsh_core::element::ElementRef) -> View {
    let action = ui.capture_hotkey.get_untracked();
    let label = action.map_or("hotkey", |action| action.label());
    let ui_key = ui.clone();
    let ui_cancel_button = ui.clone();
    view()
        .absolute()
        .inset_0()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(hsla(0.0, 0.0, 0.0, 0.55))
        .focusable(true)
        .element_ref(&capture_ref)
        .capture_keys(KeyCapture::All)
        .on_key_down(move |event: &KeyEvent| ui_key.capture_hotkey_event(event))
        .child(
            view()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .w(px(360.0))
                .p(px(18.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .child(
                    text("Set global hotkey")
                        .font_family("Space Grotesk")
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(format!("Press the shortcut for: {label}"))
                        .text_size(px(12.5))
                        .text_color(move || theme().foreground),
                )
                .child(
                    text("Requires Ctrl, Alt, Win or F1–F24 · Esc cancels")
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground)
                        .text_center(),
                )
                .child(
                    action_button("Cancel", false)
                        .px(px(18.0))
                        .on_press(move || ui_cancel_button.cancel_hotkey_capture()),
                ),
        )
}

// ---------------------------------------------------------------------------
// Left column: header, preview, status, stats, activity
// ---------------------------------------------------------------------------

fn build_left_column(ui: &Ui, slot: Arc<PreviewSlot>) -> View {
    view()
        .w(px(PREVIEW_W))
        .flex_shrink_0()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(build_header(ui))
        .child(build_preview(ui, slot))
        .child(build_status(ui))
        .child(build_stats(ui))
        .child(build_activity(ui))
}

fn build_header(ui: &Ui) -> View {
    let u_dot = ui.clone();
    let u_text = ui.clone();
    let u_settings = ui.clone();
    // P.A.W. horizontal lockup (Ink wordmark, Ink brackets, Signal paw) followed
    // by the brand tagline. It replaces the old plain-text title/subtitle; the
    // product name is in the lockup, so AT still gets it via the image label
    // below if needed.
    let logo = image(nsh_core::element::ImageSrc::rgba(
        LOGO_W,
        LOGO_H,
        LOGO_RGBA.to_vec(),
    ))
    .h(px(30.0))
    .w(px(120.0));
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .h(px(44.0))
        .flex_shrink_0()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(11.0))
                .child(logo)
                .child(view().w(px(1.0)).h(px(18.0)).bg(move || theme().border))
                .child(
                    text(BRAND_TAGLINE)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .font_family("Space Grotesk")
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .px(px(11.0))
                        .py(px(6.0))
                        .rounded_full()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .child(
                            view()
                                .size(px(8.0))
                                .rounded_full()
                                .bg(move || phase_color(u_dot.phase.get())),
                        )
                        .child(
                            text(move || phase_label(u_text.phase.get()))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family("Space Grotesk")
                                .text_color(move || theme().foreground),
                        ),
                )
                .child(
                    action_button("Settings", false)
                        .h(px(30.0))
                        .px(px(12.0))
                        .on_press(move || u_settings.open_settings()),
                ),
        )
}

fn build_preview(ui: &Ui, slot: Arc<PreviewSlot>) -> View {
    let u_tick = ui.clone();
    let u_click = ui.clone();
    let u_placeholder_cond = ui.clone();
    let u_placeholder = ui.clone();
    let u_badge_cond = ui.clone();
    let u_badge = ui.clone();
    view()
        .w(px(PREVIEW_W))
        .h(px(PREVIEW_H))
        .flex_shrink_0()
        .relative()
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(rgb(0x0b0c0f))
        .on_press(move |event: &PressEvent| {
            u_click.preview_clicked(event.position.x.0, event.position.y.0);
        })
        .child(
            gpu_view()
                // Exactly the container's box: press coordinates map 1:1 to
                // the aspect-fit math in `normalize_preview_point`.
                .w(px(PREVIEW_W))
                .h(px(PREVIEW_H))
                .prop("tick", move || {
                    nsh_core::JsonValue::from(i64::try_from(u_tick.tick.get()).unwrap_or(i64::MAX))
                })
                .renderer(move || Nv12Renderer::new(Arc::clone(&slot))),
        )
        .child(when(
            move || !u_placeholder_cond.has_preview.get(),
            move || build_placeholder(&u_placeholder),
        ))
        .child(when(
            move || u_badge_cond.has_preview.get(),
            move || build_preview_badge(&u_badge),
        ))
        // Border drawn as a non-interactive overlay so the GPU view keeps the
        // full 700x394 box (a layout border would shrink the content box).
        .child(
            view()
                .absolute()
                .inset_0()
                .rounded(px(10.0))
                .border_1()
                .border_color(move || theme().border)
                .pointer_events(PointerEvents::None),
        )
}

fn build_placeholder(ui: &Ui) -> View {
    let u_title = ui.clone();
    let u_phase = ui.clone();
    let u_endpoint = ui.clone();
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(
            view()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .px(px(24.0))
                .child(
                    text(move || placeholder_title(u_title.phase.get()).to_owned())
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xd1d5db)),
                )
                .child(
                    text(move || {
                        let endpoint = u_endpoint.endpoint_connected.get();
                        placeholder_hint(u_phase.phase.get(), &endpoint)
                    })
                    .text_size(px(12.0))
                    .text_color(rgb(0x9ca3af))
                    .text_center(),
                ),
        )
}

fn build_preview_badge(ui: &Ui) -> View {
    let u_dims = ui.clone();
    view()
        .absolute()
        .left(px(10.0))
        .bottom(px(10.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(hsla(0.0, 0.0, 0.0, 0.6))
        .pointer_events(PointerEvents::None)
        .child(
            text(move || {
                u_dims
                    .preview_dims
                    .get()
                    .map_or_else(String::new, |(width, height)| {
                        format!("{width}x{height} · live")
                    })
            })
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xf9fafb)),
        )
}

fn battery_color(display: &BatteryDisplay) -> AdaptiveColor {
    let theme = theme();
    if display.stale {
        return theme.muted_foreground;
    }
    match display.level {
        BatteryLevel::Normal => theme.muted_foreground,
        // `nsh_base::Theme` has no warning token; use an adaptive amber with
        // enough contrast on both light and dark cards.
        BatteryLevel::Low => AdaptiveColor::rgb(0x92400e, 0xfbbf24),
        BatteryLevel::Critical => theme.destructive,
    }
}

/// Persistent phone battery row: a small battery glyph plus status text.
/// Non-colour labels ("Low battery"/"Critical battery", or "—" when stale)
/// carry the warning so it remains readable in greyscale.
fn build_battery_row(ui: &Ui) -> View {
    let u_glyph = ui.clone();
    let u_segments = ui.clone();
    let u_nub = ui.clone();
    let u_text = ui.clone();
    let u_color = ui.clone();
    let u_opacity = ui.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .style_when(
            move || {
                u_opacity
                    .battery_display
                    .get()
                    .is_some_and(|display| display.stale)
            },
            |s| s.opacity(0.55),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(1.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(1.0))
                        .w(px(15.0))
                        .h(px(9.0))
                        .rounded(px(2.0))
                        .border_1()
                        .border_color(move || {
                            u_glyph
                                .battery_display
                                .get()
                                .as_ref()
                                .map_or_else(|| theme().muted_foreground, battery_color)
                        })
                        .p(px(1.0))
                        .child(dynamic(move || build_battery_segments(&u_segments))),
                )
                .child(view().w(px(2.0)).h(px(4.0)).rounded(px(1.0)).bg(move || {
                    u_nub
                        .battery_display
                        .get()
                        .as_ref()
                        .map_or_else(|| theme().muted_foreground, battery_color)
                })),
        )
        .child(
            text(move || {
                u_text
                    .battery_display
                    .get()
                    .map_or_else(String::new, |display| display.text)
            })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                u_color
                    .battery_display
                    .get()
                    .as_ref()
                    .map_or_else(|| theme().muted_foreground, battery_color)
            }),
        )
}

fn build_battery_segments(ui: &Ui) -> Vec<AnyElement> {
    let Some(display) = ui.battery_display.get() else {
        return Vec::new();
    };
    let color = battery_color(&display);
    (0..4)
        .map(|index| {
            let filled = index < display.fill_segments;
            view()
                .w(px(2.0))
                .h(px(5.0))
                .rounded(px(1.0))
                .bg(if filled { color } else { color.opacity(0.2) })
                .into_element()
        })
        .collect()
}

fn build_status(ui: &Ui) -> View {
    let u_head = ui.clone();
    let u_sel = ui.clone();
    let u_audio = ui.clone();
    let u_batt_cond = ui.clone();
    let u_batt = ui.clone();
    let u_button = ui.clone();
    let u_err_cond = ui.clone();
    let u_err = ui.clone();
    view()
        .flex_col()
        .flex_shrink_0()
        .gap(px(4.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            text(move || {
                let endpoint = u_head.endpoint_connected.get();
                let peer_name = u_head.peer_name.get();
                let peer_uid = u_head.peer_uid.get();
                let mut line = status_headline(
                    u_head.phase.get(),
                    &endpoint,
                    peer_name.as_deref(),
                    peer_uid.as_deref(),
                );
                if u_head.stopping.get() {
                    line.push_str(" · stopping…");
                }
                line
            })
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || theme().card_foreground),
        )
        .child(
            text(move || {
                let selected = u_sel.selected.get();
                let output = match u_audio.audio_summary.get() {
                    Some(summary) => summary,
                    None => audio_choice_label(
                        &u_audio.audio_choice.get(),
                        &u_audio.audio_devices.get(),
                    ),
                };
                selected_line(selected.as_ref(), &output)
            })
            .text_size(px(12.0))
            .text_color(move || theme().muted_foreground),
        )
        .child(when(
            move || u_batt_cond.battery_display.get().is_some(),
            move || build_battery_row(&u_batt),
        ))
        .child(
            text(move || {
                let last = last_button_line(u_button.last_button.get());
                match (u_button.active.get(), u_button.stop_reason.get()) {
                    (false, Some(reason)) => format!("Last session stop: {reason} · {last}"),
                    _ => last,
                }
            })
            .text_size(px(11.5))
            .text_color(move || theme().muted_foreground),
        )
        .child(when(
            move || u_err_cond.last_error.get().is_some(),
            move || {
                text(move || format!("Error: {}", u_err.last_error.get().unwrap_or_default()))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || theme().destructive)
            },
        ))
}

fn stat_tile(label: &'static str, value: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_col()
        .gap(px(1.0))
        .w(px(162.0))
        .child(
            text(value)
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text(label)
                .text_size(px(10.5))
                .text_color(move || theme().muted_foreground),
        )
}

fn build_stats(ui: &Ui) -> View {
    let u_fps = ui.clone();
    let u_decoded = ui.clone();
    let u_published = ui.clone();
    let u_pub_err = ui.clone();
    let u_epochs = ui.clone();
    let u_audio_dec = ui.clone();
    let u_audio_samples = ui.clone();
    let u_audio_drop = ui.clone();
    view()
        .flex_col()
        .flex_shrink_0()
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(stat_tile("Video FPS (est.)", move || {
                    let value = u_fps.fps.get();
                    if value > 0.0 {
                        format!("{value:.1}")
                    } else {
                        "—".to_owned()
                    }
                }))
                .child(stat_tile("Video decoded", move || {
                    u_decoded.stats.get().video_decoded.to_string()
                }))
                .child(stat_tile("Video published", move || {
                    u_published.stats.get().video_published.to_string()
                }))
                .child(stat_tile("Publish errors", move || {
                    u_pub_err.stats.get().video_publish_errors.to_string()
                })),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(stat_tile("Epoch resets", move || {
                    u_epochs.stats.get().video_epoch_resets.to_string()
                }))
                .child(stat_tile("Audio decoded", move || {
                    u_audio_dec.stats.get().audio_decoded.to_string()
                }))
                .child(stat_tile("Audio samples", move || {
                    u_audio_samples.stats.get().audio_samples.to_string()
                }))
                .child(stat_tile("Audio dropped", move || {
                    u_audio_drop.stats.get().audio_dropped.to_string()
                })),
        )
}

fn build_activity(ui: &Ui) -> View {
    let u_lines = ui.clone();
    view()
        .flex_col()
        .flex_1()
        .min_h(px(56.0))
        .gap(px(4.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            text("Activity")
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().muted_foreground),
        )
        .child(
            // Scrollable history: the newest line sits at the top; mouse wheel
            // scrolls back through the buffered entries.
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .flex_col()
                    .gap(px(2.0))
                    .w_full()
                    .child(dynamic(move || {
                        let lines = u_lines.log_lines.get();
                        lines
                            .iter()
                            .map(|line| {
                                // Long entries wrap onto a second line (the
                                // pane scrolls) instead of being cut off.
                                text(line.clone())
                                    .text_size(px(11.5))
                                    .text_color(move || theme().muted_foreground)
                                    .into_element()
                            })
                            .collect::<Vec<AnyElement>>()
                    })),
            ),
        )
}
