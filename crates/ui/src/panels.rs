//! Sidebar panels (connection, formats, cameras, controls, shared memory)
//! and the passcode modal overlay of the `phone-as-webcam` nsh app.

use nsh_base::{
    dialog,
    input,
    select,
    theme,
    SelectEntry,
    SelectItem,
};
use nsh_core::prelude::*;
use phone_as_webcam_host::{
    DoctorCheck,
    DoctorStatus,
    UiPhase,
};

use crate::{
    controller::Ui,
    model::{
        audio_choice_label,
        audio_choices,
        current_fps,
        current_resolution,
        doctor_fix_text,
        doctor_summary,
        encode_qr_matrix,
        format_fps,
        format_pairing_countdown,
        has_microphone_target,
        is_microphone_route,
        microphone_capture_hint,
        microphone_route_default_playback_warning,
        microphone_status,
        resolutions,
        saved_device_label,
        suggested_microphone_choice,
        truncate_label,
        AudioChoice,
        ClientState,
        MicObservation,
        MicState,
        MicStatus,
        Resolution,
        DEFAULT_ENDPOINT,
        SHM_HINT,
        SHM_NAME,
        SIDEBAR_MIN_W,
        ZOOM_STEP,
        ZOOM_TRACK_W,
    },
    shell::{
        hotkey_label,
        CloseBehavior,
        HotkeyAction,
    },
    widgets::{
        action_button,
        field_label,
        hint_text,
        panel,
        text_input,
        toggle_button,
    },
};

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

pub(crate) fn build_sidebar(ui: &Ui) -> View {
    view()
        .flex_1()
        .min_w(px(SIDEBAR_MIN_W))
        .h_full()
        .min_h(px(0.0))
        .flex_col()
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(10.0))
                    .pb(px(4.0))
                    .child(build_connection_panel(ui))
                    .child(build_microphone_panel(ui))
                    .child(build_formats_panel(ui))
                    .child(build_cameras_panel(ui))
                    .child(build_controls_panel(ui))
                    .child(build_shm_panel()),
            ),
        )
}

/// Reactive "controls ready" closure (tracks `active`, `stopping`, `phase`).
fn controls_ready_reactive(ui: &Ui) -> impl Fn() -> bool + Copy + 'static {
    let active = ui.active;
    let stopping = ui.stopping;
    let phase = ui.phase;
    move || {
        let phase = phase.get();
        active.get() && !stopping.get() && matches!(phase, UiPhase::Connected | UiPhase::Streaming)
    }
}

fn codec_choice_button(label: &'static str, codec: u32, ui: &Ui) -> nsh_base::ButtonElement {
    let codec_signal = ui.codec_raw;
    let active_signal = ui.active;
    let on_press = {
        let ui = ui.clone();
        move || ui.select_codec(codec)
    };
    toggle_button(
        label.to_owned(),
        move || codec_signal.get() == codec,
        on_press,
    )
    .flex_1()
    .disabled(move || active_signal.get())
    .style_when(move || active_signal.get(), |s| s.opacity(0.55))
}

fn build_saved_devices_section(ui: &Ui) -> View {
    let u_list = ui.clone();
    view()
        .flex_col()
        .gap(px(8.0))
        .child(field_label("Devices"))
        .child(dynamic(move || build_saved_device_rows(&u_list)))
}

fn build_saved_device_rows(ui: &Ui) -> Vec<AnyElement> {
    ui.saved_devices
        .get()
        .into_iter()
        .map(|device| {
            let label = truncate_label(&saved_device_label(&device), 44);
            let endpoint = device.endpoint;
            let u_connect = ui.clone();
            let busy = {
                let active = ui.active;
                let stopping = ui.stopping;
                move || active.get() || stopping.get()
            };
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(label)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .child(hint_text("Saved phone")),
                )
                .child(
                    action_button("Connect", false)
                        .disabled(busy)
                        .style_when(busy, |s| s.opacity(0.5))
                        .on_press(move || u_connect.connect_saved_device(endpoint.clone())),
                )
                .into_element()
        })
        .collect()
}

fn build_qr_pairing_section(ui: &Ui) -> View {
    let u_pair = ui.clone();
    let pair_busy = {
        let active = ui.active;
        let stopping = ui.stopping;
        move || active.get() || stopping.get()
    };
    view()
        .flex_col()
        .gap(px(8.0))
        .child(field_label("QR pairing"))
        .child(
            action_button("Pair phone (QR)", true)
                .w_full()
                .disabled(pair_busy)
                .style_when(pair_busy, |s| s.opacity(0.5))
                .on_press(move || u_pair.open_pairing()),
        )
        .child(hint_text(
            "Scan with the phone-as-webcam Android app. Paired phones are saved so you can reconnect from the device list without scanning again.",
        ))
}

fn build_manual_connect_fields(ui: &Ui) -> View {
    let u_end_val = ui.clone();
    let u_end_change = ui.clone();
    let u_end_submit = ui.clone();
    let active_end = ui.active;
    let u_pass_val = ui.clone();
    let u_pass_change = ui.clone();
    let u_pass_submit = ui.clone();
    let active_pass = ui.active;
    view()
        .flex_col()
        .gap(px(8.0))
        .child(field_label("Phone endpoint"))
        .child(
            text_input(
                input()
                    .value(move || u_end_val.endpoint.get())
                    .placeholder(DEFAULT_ENDPOINT)
                    .on_change(move |text: &str| u_end_change.endpoint.set(text.to_owned()))
                    .on_submit(move |_: &str| {
                        // Enter must not start a second session while one runs.
                        if !u_end_submit.active.get_untracked() {
                            u_end_submit.connect(None);
                        }
                    }),
            )
            // nsh 0.10's Windows input ignores `disabled` for editing/focus;
            // `readonly` actually locks the field (plus the dimmed style).
            .readonly(move || active_end.get())
            .disabled(move || active_end.get())
            .style_when(move || active_end.get(), |s| s.opacity(0.6)),
        )
        .child(field_label("Passcode (optional)"))
        .child(
            text_input(
                input()
                    .value(move || u_pass_val.passcode.get())
                    .placeholder("Leave empty if the phone has no passcode")
                    .masked(true)
                    .on_change(move |text: &str| u_pass_change.passcode.set(text.to_owned()))
                    .on_submit(move |_: &str| {
                        if !u_pass_submit.active.get_untracked() {
                            u_pass_submit.connect(None);
                        }
                    }),
            )
            .readonly(move || active_pass.get())
            .disabled(move || active_pass.get())
            .style_when(move || active_pass.get(), |s| s.opacity(0.6)),
        )
}

fn build_connect_buttons(ui: &Ui) -> View {
    let u_connect = ui.clone();
    let u_disconnect = ui.clone();
    let show_connect = ui.manual_connect;
    let connect_busy = {
        let active = ui.active;
        let stopping = ui.stopping;
        move || active.get() || stopping.get()
    };
    let disconnect_inactive = {
        let active = ui.active;
        let stopping = ui.stopping;
        move || !active.get() || stopping.get()
    };
    view()
        .flex_row()
        .gap(px(8.0))
        .child(when(
            move || show_connect.get(),
            move || {
                let u_connect = u_connect.clone();
                action_button("Connect", true)
                    .flex_1()
                    .disabled(connect_busy)
                    .style_when(connect_busy, |s| s.opacity(0.5))
                    .on_press(move || {
                        u_connect.connect(None);
                    })
            },
        ))
        .child(
            action_button("Disconnect", false)
                .flex_1()
                .disabled(disconnect_inactive)
                .style_when(disconnect_inactive, |s| s.opacity(0.5))
                .on_press(move || u_disconnect.disconnect()),
        )
}

fn build_connection_panel(ui: &Ui) -> View {
    let has_devices = ui.clone();
    let devices_section = ui.clone();
    let qr_selected = ui.clone();
    let manual_selected = ui.clone();
    let show_qr = ui.clone();
    let show_manual = ui.clone();
    let qr_cond = ui.clone();
    let qr_section = ui.clone();
    let manual_cond = ui.clone();
    let manual_fields = ui.clone();
    let row_cond = ui.clone();
    let connect_buttons = ui.clone();
    let toggle_busy = {
        let active = ui.active;
        let stopping = ui.stopping;
        move || active.get() || stopping.get()
    };
    let toggle_busy_manual = toggle_busy;
    let u_audio_label = ui.clone();
    let u_audio_press = ui.clone();
    let active_audio = ui.active;
    let u_refresh = ui.clone();
    let u_audio_cond = ui.clone();
    let u_audio_list = ui.clone();
    let u_audio_err_cond = ui.clone();
    let u_audio_err = ui.clone();

    panel("Connection")
        .child(when(
            move || !has_devices.saved_devices.get().is_empty(),
            move || build_saved_devices_section(&devices_section),
        ))
        .child(field_label("Add phone"))
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child(
                    toggle_button(
                        "QR pairing",
                        move || !qr_selected.manual_connect.get(),
                        move || show_qr.show_qr_pairing(),
                    )
                    .flex_1()
                    .disabled(toggle_busy)
                    .style_when(toggle_busy, |s| s.opacity(0.55)),
                )
                .child(
                    toggle_button(
                        "Manual connect",
                        move || manual_selected.manual_connect.get(),
                        move || show_manual.show_manual_connect(),
                    )
                    .flex_1()
                    .disabled(toggle_busy_manual)
                    .style_when(toggle_busy_manual, |s| s.opacity(0.55)),
                ),
        )
        .child(when(
            move || !qr_cond.manual_connect.get(),
            move || build_qr_pairing_section(&qr_section),
        ))
        .child(when(
            move || manual_cond.manual_connect.get(),
            move || build_manual_connect_fields(&manual_fields),
        ))
        .child(field_label("Codec"))
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child(codec_choice_button("H.264", 1, ui))
                .child(codec_choice_button("HEVC", 2, ui)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(field_label("Audio output"))
                .child(
                    action_button("Refresh", false)
                        .h(px(24.0))
                        .px(px(8.0))
                        .on_press(move || u_refresh.refresh_audio(true)),
                ),
        )
        .child(
            action_button(
                move || {
                    let devices = u_audio_label.audio_devices.get();
                    let choice = u_audio_label.audio_choice.get();
                    let open = u_audio_label.audio_open.get();
                    format!(
                        "{} {}",
                        audio_choice_label(&choice, &devices),
                        if open { "▴" } else { "▾" }
                    )
                },
                false,
            )
            .w_full()
            .disabled(move || active_audio.get())
            .style_when(move || active_audio.get(), |s| s.opacity(0.6))
            .on_press(move || u_audio_press.toggle_audio_list()),
        )
        .child(when(
            move || u_audio_cond.audio_open.get(),
            move || build_audio_list(&u_audio_list),
        ))
        .child(when(
            move || u_audio_err_cond.audio_error.get().is_some(),
            move || {
                text(move || u_audio_err.audio_error.get().unwrap_or_default())
                    .text_size(px(11.5))
                    .text_color(move || theme().destructive)
            },
        ))
        .child(when(
            move || {
                row_cond.manual_connect.get() || row_cond.active.get() || row_cond.stopping.get()
            },
            move || build_connect_buttons(&connect_buttons),
        ))
}

fn build_audio_list(ui: &Ui) -> View {
    let u_list = ui.clone();
    view()
        .w_full()
        .flex_col()
        .gap(px(4.0))
        .p(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .child(dynamic(move || build_audio_rows(&u_list)))
}

fn build_audio_rows(ui: &Ui) -> Vec<AnyElement> {
    let devices = ui.audio_devices.get();
    let current = ui.audio_choice.get();
    audio_choices(&devices)
        .into_iter()
        .map(|choice| {
            let selected = choice == current;
            let label = audio_choice_label(&choice, &devices);
            let on_press = {
                let ui = ui.clone();
                move || ui.set_audio_choice(choice.clone())
            };
            action_button(label, selected)
                .w_full()
                .h(px(28.0))
                .justify_start()
                .selected(selected)
                .on_press(on_press)
                .into_element()
        })
        .collect()
}

fn build_formats_panel(ui: &Ui) -> View {
    let u_list = ui.clone();
    panel("Formats").child(
        view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(dynamic(move || build_format_rows(&u_list))),
    )
}

fn select_trigger(label: String, enabled: bool) -> View {
    view()
        .w_full()
        .h(px(32.0))
        .px(px(10.0))
        .flex_row()
        .items_center()
        .justify_between()
        .rounded(px(7.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .style_when(!enabled, |s| s.opacity(0.6))
        .child(
            text(label)
                .font_family("Space Grotesk")
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().secondary_foreground),
        )
        .child(
            text("▾")
                .text_size(px(11.0))
                .text_color(move || theme().secondary_foreground),
        )
}

fn build_format_select(
    label: &'static str,
    items: Vec<SelectItem>,
    current_value: Option<SharedString>,
    enabled: bool,
    on_change: impl Fn(&Option<SharedString>) + 'static,
) -> View {
    let display = items
        .iter()
        .find(|item| {
            current_value
                .as_ref()
                .is_some_and(|value| value == &item.value)
        })
        .map_or_else(|| "—".to_owned(), |item| item.title.to_string());
    let value_for_state = current_value.clone();
    let value_for_mark = current_value;
    view()
        .w_full()
        .flex_col()
        .gap(px(4.0))
        .child(field_label(label))
        .child(
            select()
                .w_full()
                .items(items)
                .value(move || value_for_state.clone())
                .disabled(!enabled)
                .accessibility_label(label)
                .trigger(select_trigger(display, enabled))
                .popup_style(|s| {
                    s.p(px(4.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
                })
                .item_style(|s| {
                    s.px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .text_size(px(12.5))
                        .text_color(move || theme().foreground)
                })
                .render_item(move |entry: &SelectEntry| {
                    let mark = if value_for_mark
                        .as_ref()
                        .is_some_and(|value| value == &entry.value)
                    {
                        "✓ "
                    } else {
                        "  "
                    };
                    text(format!("{mark}{}", entry.title))
                })
                .on_change(on_change),
        )
}

fn build_format_rows(ui: &Ui) -> Vec<AnyElement> {
    let formats = ui.formats.get();
    let selected = ui.selected.get();
    let active = ui.active.get();
    let stopping = ui.stopping.get();
    let phase = ui.phase.get();
    let resolution_list = resolutions(&formats);
    if resolution_list.is_empty() {
        let hint = if active {
            "Waiting for the phone's format list…"
        } else {
            "Formats appear after connecting to a phone."
        };
        return vec![hint_text(hint).into_element()];
    }
    let enabled = active && !stopping && matches!(phase, UiPhase::Connected | UiPhase::Streaming);
    let Some(current_resolution) = current_resolution(&formats, selected.as_ref()) else {
        return vec![hint_text("Waiting for the phone's format list…").into_element()];
    };
    let fps_options = crate::model::fps_for(
        &formats,
        current_resolution.width,
        current_resolution.height,
    );
    let current_fps_value = current_fps(&formats, selected.as_ref(), current_resolution);

    let resolution_items = resolution_list
        .iter()
        .map(|resolution| SelectItem::new(resolution.value(), resolution.label()))
        .collect();
    let fps_items = fps_options
        .iter()
        .map(|&fps| {
            let value = format_fps(fps);
            let title = format!("{} fps", format_fps(fps));
            SelectItem::new(value, title)
        })
        .collect();

    let on_resolution = {
        let ui = ui.clone();
        move |value: &Option<SharedString>| {
            if let Some(resolution) = value.as_deref().and_then(Resolution::parse) {
                ui.select_resolution(resolution);
            }
        }
    };
    let on_fps = {
        let ui = ui.clone();
        move |value: &Option<SharedString>| {
            if let Some(fps) = value.as_deref().and_then(|value| value.parse::<f32>().ok()) {
                ui.select_fps(fps);
            }
        }
    };

    let row = view()
        .w_full()
        .flex_row()
        .gap(px(8.0))
        .child(view().flex_1().min_w(px(0.0)).child(build_format_select(
            "Resolution",
            resolution_items,
            Some(SharedString::from(current_resolution.value())),
            enabled,
            on_resolution,
        )))
        .child(
            view()
                .w(px(110.0))
                .flex_shrink_0()
                .child(build_format_select(
                    "FPS",
                    fps_items,
                    current_fps_value.map(|fps| SharedString::from(format_fps(fps))),
                    enabled,
                    on_fps,
                )),
        );
    vec![row.into_element()]
}

pub(crate) fn build_settings_drawer(ui: &Ui) -> View {
    let u_rows = ui.clone();
    let u_hide = ui.clone();
    let u_quit = ui.clone();
    let u_close = ui.clone();
    let u_backdrop = ui.clone();
    let u_doctor = ui.clone();
    let u_doctor_run = ui.clone();
    let u_doctor_fix = ui.clone();
    view()
        .absolute()
        .inset_0()
        .child(
            view()
                .absolute()
                .inset_0()
                .bg(hsla(0.0, 0.0, 0.0, 0.45))
                .on_press(move || u_backdrop.close_settings()),
        )
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .w(px(380.0))
                .flex_col()
                .border_l_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(14.0))
                        .py(px(12.0))
                        .border_b_1()
                        .border_color(move || theme().border)
                        .child(
                            text("Settings")
                                .font_family("Space Grotesk")
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            action_button("Close", false)
                                .h(px(26.0))
                                .px(px(10.0))
                                .on_press(move || u_close.close_settings()),
                        ),
                )
                .child(
                    scroll().flex_1().min_h(px(0.0)).w_full().child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(10.0))
                            .p(px(14.0))
                            .child(field_label("Close button"))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        toggle_button(
                                            "Hide to tray",
                                            move || {
                                                u_hide.shell.get().close_behavior
                                                    == CloseBehavior::HideToTray
                                            },
                                            {
                                                let u_hide = ui.clone();
                                                move || {
                                                    u_hide
                                                        .set_close_behavior(CloseBehavior::HideToTray);
                                                }
                                            },
                                        )
                                        .flex_1(),
                                    )
                                    .child(
                                        toggle_button(
                                            "Quit application",
                                            move || {
                                                u_quit.shell.get().close_behavior
                                                    == CloseBehavior::QuitApplication
                                            },
                                            {
                                                let u_quit = ui.clone();
                                                move || {
                                                    u_quit.set_close_behavior(
                                                        CloseBehavior::QuitApplication,
                                                    );
                                                }
                                            },
                                        )
                                        .flex_1(),
                                    ),
                            )
                            .child(hint_text(
                                "Hide to tray keeps streaming, audio and the virtual camera running; Quit from the tray ends the app.",
                            ))
                            .child(field_label("Global hotkeys"))
                            .child(dynamic(move || build_hotkey_rows(&u_rows)))
                            .child(hint_text(
                                "Defaults: Ctrl+Alt+W show/hide, Ctrl+Alt+S streaming, Ctrl+Alt+M mute. Press Capture, then the keys; Esc cancels.",
                            ))
                            .child(field_label("Camera doctor"))
                            .child(hint_text(
                                "Checks Windows 11 Media Foundation virtual-camera files, COM registration, SHM directory and per-user visibility. Repair camera re-registers the per-user camera without admin; missing files, COM registration or the SHM directory still need the elevated register.ps1.",
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        action_button("Run doctor", true)
                                            .flex_1()
                                            .on_press(move || u_doctor_run.run_doctor(false)),
                                    )
                                    .child(
                                        action_button("Repair camera", false)
                                            .flex_1()
                                            .on_press(move || u_doctor_fix.run_doctor(true)),
                                    ),
                            )
                            .child(dynamic(move || build_doctor_results(&u_doctor))),
                    ),
                ),
        )
}

/// Colour for a doctor check row: failures destructive, warnings amber
/// (matching the battery/mic warning colour), ok foreground, info muted.
fn doctor_status_color(status: DoctorStatus) -> AdaptiveColor {
    match status {
        DoctorStatus::Ok => theme().foreground,
        DoctorStatus::Warn => AdaptiveColor::rgb(0x92400e, 0xfbbf24),
        DoctorStatus::Fail => theme().destructive,
        DoctorStatus::Info => theme().muted_foreground,
    }
}

fn build_doctor_results(ui: &Ui) -> Vec<AnyElement> {
    let Some(report) = ui.doctor_report.get() else {
        return vec![hint_text(
            "Run the doctor to check the virtual-camera install, registration and visibility.",
        )
        .into_element()];
    };
    let failures = report.failures();
    let warnings = report.warnings();
    let summary = doctor_summary(&report);
    let summary_color = move || {
        if failures > 0 {
            theme().destructive
        } else if warnings > 0 {
            AdaptiveColor::rgb(0x92400e, 0xfbbf24)
        } else {
            theme().foreground
        }
    };
    let mut rows = vec![text(summary)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(summary_color)
        .into_element()];
    rows.extend(report.checks.into_iter().map(build_doctor_check_row));
    rows
}

fn build_doctor_check_row(check: DoctorCheck) -> AnyElement {
    let status = check.status;
    let mut row = view()
        .flex_col()
        .gap(px(2.0))
        .p(px(7.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .child(
            text(format!("{} {}", status.symbol(), check.label))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || doctor_status_color(status)),
        )
        .child(
            text(check.detail)
                .text_size(px(11.0))
                .text_color(move || doctor_status_color(status)),
        );
    if let Some(fix) = check.fix {
        row = row.child(
            text(format!("Fix: {}", doctor_fix_text(&fix)))
                .text_size(px(11.0))
                .text_color(move || doctor_status_color(status)),
        );
    }
    row.into_element()
}

fn build_hotkey_rows(ui: &Ui) -> Vec<AnyElement> {
    let bindings = ui.shell.get().hotkeys;
    let errors = ui.hotkey_errors.get();
    HotkeyAction::ALL
        .iter()
        .map(|&action| {
            let binding = bindings.get(action).map(hotkey_label);
            let display = binding.clone().unwrap_or_else(|| "Not set".to_owned());
            let has_binding = binding.is_some();
            let error = errors.get(&action).cloned();
            let ui_capture = ui.clone();
            let ui_clear = ui.clone();
            view()
                .flex_col()
                .gap(px(3.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    text(action.label())
                                        .text_size(px(12.0))
                                        .text_color(move || theme().foreground),
                                )
                                .child(hint_text(display)),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(4.0))
                                .child(
                                    action_button("Capture", false)
                                        .h(px(24.0))
                                        .px(px(8.0))
                                        .on_press(move || {
                                            ui_capture.begin_hotkey_capture(action);
                                        }),
                                )
                                .child(
                                    action_button("Clear", false)
                                        .h(px(24.0))
                                        .px(px(8.0))
                                        .disabled(!has_binding)
                                        .style_when(!has_binding, |s| s.opacity(0.5))
                                        .on_press(move || ui_clear.clear_hotkey(action)),
                                ),
                        ),
                )
                .when(error.is_some(), |row| {
                    row.child(
                        text(error.unwrap_or_default())
                            .text_size(px(11.0))
                            .text_color(move || theme().destructive),
                    )
                })
                .into_element()
        })
        .collect()
}

fn build_cameras_panel(ui: &Ui) -> View {
    let u_list = ui.clone();
    let u_next = ui.clone();
    let ready = controls_ready_reactive(ui);
    panel("Cameras")
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .child(dynamic(move || build_camera_rows(&u_list))),
        )
        .child(
            action_button("Next camera", false)
                .w_full()
                .disabled(move || !ready())
                .style_when(move || !ready(), |s| s.opacity(0.55))
                .on_press(move || u_next.next_camera()),
        )
}

fn build_camera_rows(ui: &Ui) -> Vec<AnyElement> {
    let cameras = ui.cameras.get();
    let current = ui.camera_index.get();
    let active = ui.active.get();
    let stopping = ui.stopping.get();
    let phase = ui.phase.get();
    if cameras.is_empty() {
        return vec![hint_text("Phone did not report a camera list").into_element()];
    }
    let enabled = active && !stopping && matches!(phase, UiPhase::Connected | UiPhase::Streaming);
    cameras
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let selected = u32::try_from(index).is_ok_and(|index| index == current);
            let label = format!("{index}: {}", truncate_label(name, 22));
            let on_press = {
                let ui = ui.clone();
                move || ui.select_camera(index)
            };
            action_button(label, selected)
                .selected(selected)
                .disabled(!enabled)
                .style_when(!enabled, |s| s.opacity(0.6))
                .on_press(on_press)
                .into_element()
        })
        .collect()
}

fn control_toggle<S, A>(
    ui: &Ui,
    label: impl Fn(&ClientState) -> String + Copy + 'static,
    is_on: S,
    action: A,
) -> nsh_base::ButtonElement
where
    S: Fn(&ClientState) -> bool + Copy + 'static,
    A: Fn(&Ui) + 'static,
{
    let client_label = ui.client;
    let client_state = ui.client;
    let ready = controls_ready_reactive(ui);
    let on_press = {
        let ui = ui.clone();
        move || action(&ui)
    };
    toggle_button(
        move || label(&client_label.get()),
        move || is_on(&client_state.get()),
        on_press,
    )
    .flex_1()
    .disabled(move || !ready())
    .style_when(move || !ready(), |s| s.opacity(0.55))
}

fn build_zoom_control(ui: &Ui) -> View {
    let u_val = ui.clone();
    let u_track = ui.clone();
    let u_fill = ui.clone();
    let u_minus = ui.clone();
    let u_plus = ui.clone();
    let track_ready = controls_ready_reactive(ui);
    let minus_ready = controls_ready_reactive(ui);
    let plus_ready = controls_ready_reactive(ui);
    view()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(field_label("Zoom"))
                .child(
                    text(move || format!("{} / 100", u_val.client.get().zoom))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .w(px(ZOOM_TRACK_W))
                        .h(px(22.0))
                        .relative()
                        .rounded(px(6.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().secondary)
                        .disabled(move || !track_ready())
                        .style_when(move || !track_ready(), |s| s.opacity(0.55))
                        .on_press(move |event: &PressEvent| {
                            u_track.zoom_from_track(event.position.x.0);
                        })
                        .child(
                            view()
                                .absolute()
                                .left(px(0.0))
                                .top(px(0.0))
                                .bottom(px(0.0))
                                .w(move || relative(u_fill.client.get().zoom as f32 / 100.0))
                                .bg(move || theme().primary)
                                .pointer_events(PointerEvents::None),
                        ),
                )
                .child(
                    action_button("−", false)
                        .w(px(34.0))
                        .px(px(0.0))
                        .disabled(move || !minus_ready())
                        .style_when(move || !minus_ready(), |s| s.opacity(0.55))
                        .on_press(move || u_minus.step_zoom(-ZOOM_STEP)),
                )
                .child(
                    action_button("+", false)
                        .w(px(34.0))
                        .px(px(0.0))
                        .disabled(move || !plus_ready())
                        .style_when(move || !plus_ready(), |s| s.opacity(0.55))
                        .on_press(move || u_plus.step_zoom(ZOOM_STEP)),
                ),
        )
        .child(hint_text(
            "Click the bar or use − / + to zoom the phone camera (0–100).",
        ))
}

fn build_focus_controls(ui: &Ui) -> View {
    let u_center = ui.clone();
    let u_auto = ui.clone();
    let center_ready = controls_ready_reactive(ui);
    let auto_ready = controls_ready_reactive(ui);
    view()
        .flex_col()
        .gap(px(6.0))
        .child(field_label("Focus"))
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child(
                    action_button("AF at center", false)
                        .flex_1()
                        .disabled(move || !center_ready())
                        .style_when(move || !center_ready(), |s| s.opacity(0.55))
                        .on_press(move || u_center.focus_center()),
                )
                .child(
                    action_button("Focus auto (unlock)", false)
                        .flex_1()
                        .disabled(move || !auto_ready())
                        .style_when(move || !auto_ready(), |s| s.opacity(0.55))
                        .on_press(move || u_auto.focus_auto()),
                ),
        )
        .child(hint_text(
            "Click the preview to tap-focus (and lock AE/AWB) at that point while streaming.",
        ))
}

fn mic_panel_state(ui: &Ui) -> (MicStatus, bool) {
    let active = ui.active.get();
    let stopping = ui.stopping.get();
    let phase = ui.phase.get();
    let controls_ready =
        active && !stopping && matches!(phase, UiPhase::Connected | UiPhase::Streaming);
    let selected = ui.selected.get();
    let audio_enabled = selected.as_ref().map(|selected| selected.audio_enable);
    let audio_available = ui.format_audio_available.get();
    let echo = ui.phone_mic_echo.get();
    let optimistic_on = ui.client.get().mic_on;
    let audio_error = ui.audio_open_error.get();
    let audio_stalled = ui.audio_stalled.get();
    let audio_status = ui.audio_status.get();
    let observation = MicObservation {
        active,
        controls_ready,
        audio_enabled,
        audio_available,
        echo,
        optimistic_on,
        audio_error: audio_error.as_deref(),
        audio_stalled,
        audio_status: audio_status.as_ref(),
    };
    let status = microphone_status(&observation);
    let is_on = status.is_on(&observation);
    (status, is_on)
}

fn mic_state_color(state: MicState) -> AdaptiveColor {
    match state {
        MicState::Live => theme().foreground,
        MicState::Muted => theme().muted_foreground,
        MicState::Unavailable => theme().destructive,
        MicState::NotRouted => AdaptiveColor::rgb(0x92400e, 0xfbbf24),
    }
}

fn build_mic_level(ui: &Ui) -> View {
    let u_fill = ui.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text("Test level")
                .text_size(px(10.5))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(dynamic(move || {
                    let peak = u_fill
                        .audio_status
                        .get()
                        .map_or(0.0, |status| status.peak_level);
                    let level = peak.sqrt().clamp(0.0, 1.0);
                    let filled = ((level * 12.0).floor() as usize).min(12);
                    (0..12)
                        .map(|index| {
                            let on = index < filled;
                            view()
                                .w(px(6.0))
                                .h(px(10.0))
                                .rounded(px(1.0))
                                .bg(if on {
                                    theme().primary
                                } else {
                                    theme().secondary
                                })
                                .into_element()
                        })
                        .collect::<Vec<AnyElement>>()
                })),
        )
}

fn build_microphone_panel(ui: &Ui) -> View {
    let u_toggle = ui.clone();
    let u_toggle_label = ui.clone();
    let u_toggle_ready = ui.clone();
    let u_toggle_style = ui.clone();
    let u_status = ui.clone();
    let u_status_color = ui.clone();
    let u_detail_cond = ui.clone();
    let u_detail = ui.clone();
    let u_guide = ui.clone();
    let u_rescan = ui.clone();
    let u_use = ui.clone();
    let u_manual = ui.clone();
    panel("Audio & microphone")
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("Phone microphone")
                        .text_size(px(12.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    action_button(
                        move || {
                            let (_, on) = mic_panel_state(&u_toggle_label);
                            if on { "● ON" } else { "○ OFF" }.to_owned()
                        },
                        false,
                    )
                    .h(px(28.0))
                    .px(px(10.0))
                    .disabled(move || !mic_panel_state(&u_toggle_ready).0.toggle_enabled)
                    .style_when(
                        move || !mic_panel_state(&u_toggle_style).0.toggle_enabled,
                        |s| s.opacity(0.55),
                    )
                    .on_press(move || u_toggle.toggle_mic()),
                ),
        )
        .child(
            text(move || mic_panel_state(&u_status).0.label)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || mic_state_color(mic_panel_state(&u_status_color).0.state)),
        )
        .child(when(
            move || mic_panel_state(&u_detail_cond).0.detail.is_some(),
            move || {
                let detail_ui = u_detail.clone();
                text(move || {
                    mic_panel_state(&detail_ui)
                        .0
                        .detail
                        .unwrap_or_default()
                })
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
            },
        ))
        .child(build_mic_level(ui))
        .child(hint_text(
            "Audio route changes apply on the next Connect.",
        ))
        .child(dynamic(move || {
            let devices = u_guide.audio_devices.get();
            if has_microphone_target(&devices) {
                let choice = u_guide.audio_choice.get();
                let audio_status = u_guide.audio_status.get();
                let capture = microphone_capture_hint(&choice, &devices, audio_status.as_ref());
                let route_selected = is_microphone_route(&choice, &devices);
                let active = u_guide.active.get();
                let mut rows = Vec::new();
                if !route_selected && !active {
                    if let Some(AudioChoice::Device(name)) =
                        suggested_microphone_choice(&devices)
                    {
                        rows.push(
                            text(format!("Virtual cable detected: {name}"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground)
                                .into_element(),
                        );
                        let use_ui = u_use.clone();
                        rows.push(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    action_button("Use as microphone", true)
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .on_press(move || use_ui.use_microphone_route()),
                                )
                                .child(hint_text("or pick it in Audio output above"))
                                .into_element(),
                        );
                    }
                }
                let tip = if route_selected {
                    format!(
                        "Tip: in Zoom, Teams, Discord or Google Meet choose “{capture}” as the microphone."
                    )
                } else if active {
                    format!(
                        "Not routed to a microphone. Disconnect, select the virtual cable under Audio output, reconnect, then choose “{capture}” as the microphone in your meeting app."
                    )
                } else {
                    format!(
                        "After selecting the route, choose “{capture}” as the microphone in Zoom, Teams, Discord or Google Meet."
                    )
                };
                rows.push(hint_text(tip).into_element());
                if let Some(warning) =
                    microphone_route_default_playback_warning(&choice, &devices)
                {
                    rows.push(
                        text(warning)
                            .text_size(px(11.0))
                            .text_color(move || theme().destructive)
                            .into_element(),
                    );
                }
                rows
            } else {
                vec![
                    text("No virtual audio cable found.")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground)
                        .into_element(),
                    hint_text(
                        "1. Install the Windows-signed VB-CABLE driver. The P.A.W. Windows setup can bundle the official VB-CABLE package with your consent; you can also install VB-Cable, VoiceMeeter or Virtual Audio Cable yourself. Secure Boot can stay on.",
                    )
                    .into_element(),
                    hint_text(
                        "2. Press Rescan, then select the cable's render endpoint (for example phone as webcam playback or CABLE Input) under Audio output.",
                    )
                    .into_element(),
                    hint_text(
                        "3. In Zoom, Teams, Discord, Google Meet or OBS, choose the cable's capture endpoint (for example phone as webcam microphone or CABLE Output) as the microphone. Speakers/headphones still work without a cable.",
                    )
                    .into_element(),
                    {
                        let rescan_ui = u_rescan.clone();
                        action_button("Rescan", true)
                            .on_press(move || rescan_ui.refresh_audio(true))
                            .into_element()
                    },
                ]
            }
        }))
        .child(dynamic(move || build_manual_pairing(&u_manual)))
}

fn build_manual_pairing(ui: &Ui) -> View {
    let captures = ui.audio_captures.get();
    if captures.is_empty() {
        return view();
    }
    let choice = ui.audio_choice.get();
    let devices = ui.audio_devices.get();
    let open = ui.audio_manual_open.get();
    let render = match &choice {
        AudioChoice::Device(name) => Some(name.clone()),
        _ => None,
    };
    let selected_capture = render
        .as_ref()
        .and_then(|name| devices.iter().find(|device| device.name == *name))
        .and_then(|device| device.microphone_capture.clone());
    let toggle_ui = ui.clone();
    let mut root = view().flex_col().gap(px(4.0)).child(
        action_button(
            if open {
                "Hide capture list"
            } else {
                "Pair capture manually"
            },
            false,
        )
        .h(px(28.0))
        .px(px(10.0))
        .on_press(move || toggle_ui.toggle_manual_capture_list()),
    );
    if open {
        if render.is_some() {
            for capture in captures {
                let selected = selected_capture.as_deref() == Some(capture.as_str());
                let pair_ui = ui.clone();
                let capture_for_press = capture.clone();
                root = root.child(
                    action_button(capture, selected)
                        .w_full()
                        .h(px(28.0))
                        .justify_start()
                        .selected(selected)
                        .on_press(move || pair_ui.pair_capture_manually(capture_for_press.clone())),
                );
            }
        } else {
            root = root.child(hint_text(
                "Select the cable's playback device under Audio output first, then choose its capture endpoint here.",
            ));
        }
    }
    root
}

fn build_controls_panel(ui: &Ui) -> View {
    panel("Controls")
        .child(view().flex_row().gap(px(8.0)).child(control_toggle(
            ui,
            |state| {
                if state.mirror {
                    "Mirror: On".to_owned()
                } else {
                    "Mirror: Off".to_owned()
                }
            },
            |state| state.mirror,
            Ui::toggle_mirror,
        )))
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child(control_toggle(
                    ui,
                    |state| {
                        if state.ae_locked {
                            "AE/AWB: Locked".to_owned()
                        } else {
                            "AE/AWB: Unlocked".to_owned()
                        }
                    },
                    |state| state.ae_locked,
                    Ui::toggle_ae_lock,
                ))
                .child(control_toggle(
                    ui,
                    |state| {
                        if state.flash_on {
                            "Flash: On".to_owned()
                        } else {
                            "Flash: Off".to_owned()
                        }
                    },
                    |state| state.flash_on,
                    Ui::toggle_flash,
                )),
        )
        .child(build_zoom_control(ui))
        .child(build_focus_controls(ui))
}

fn build_shm_panel() -> View {
    panel("Virtual camera output")
        .child(
            text(SHM_NAME)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(hint_text(SHM_HINT))
}

// ---------------------------------------------------------------------------
// QR pairing modal
// ---------------------------------------------------------------------------

fn build_qr_rows(ui: &Ui) -> Vec<AnyElement> {
    let Some(text) = ui.pairing_qr.get() else {
        return Vec::new();
    };
    let matrix = match encode_qr_matrix(&text) {
        Ok(matrix) => matrix,
        Err(error) => {
            return vec![hint_text(error).into_element()];
        }
    };
    let cell = 5.0;
    let size = matrix.width;
    let grid = (0..size).fold(view().flex_col().gap(px(0.0)), |col, y| {
        let row = (0..size).fold(view().flex_row().gap(px(0.0)), |row, x| {
            let dark = matrix.is_dark(x, y);
            row.child(view().w(px(cell)).h(px(cell)).bg(if dark {
                rgb(0x111111)
            } else {
                rgb(0xffffff)
            }))
        });
        col.child(row)
    });
    vec![view()
        .p(px(8.0))
        .rounded(px(8.0))
        .bg(rgb(0xffffff))
        .border_1()
        .border_color(move || theme().border)
        .child(grid)
        .into_element()]
}

pub(crate) fn build_pairing_modal(ui: &Ui) -> AnyElement {
    let u_qr = ui.clone();
    let u_count = ui.clone();
    let u_err_cond = ui.clone();
    let u_err = ui.clone();
    let u_regen = ui.clone();
    let u_cancel = ui.clone();
    let u_dialog_cancel = ui.clone();
    dialog()
        .label("Pair a phone")
        .animation(ModalAnimation::Fade)
        .auto_focus(true)
        .close_on_escape(true)
        .on_cancel(move || u_dialog_cancel.cancel_pairing())
        .child(
            overlay()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.55))
                .child(
                    view()
                        .w(px(380.0))
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .p(px(18.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .child(
                            text("Pair a phone")
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("In the phone-as-webcam Android app, tap Scan QR to pair and point the camera at this code. The QR is single-use and expires.")
                                .text_size(px(12.5))
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(dynamic(move || build_qr_rows(&u_qr)))
                        .child(
                            text(move || {
                                if u_count.pairing_qr.get().is_some() {
                                    format!(
                                        "Expires in {}",
                                        format_pairing_countdown(u_count.pairing_remaining.get())
                                    )
                                } else {
                                    String::new()
                                }
                            })
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().foreground),
                        )
                        .child(when(
                            move || u_err_cond.pairing_error.get().is_some(),
                            move || {
                                text(move || u_err.pairing_error.get().unwrap_or_default())
                                    .text_size(px(12.0))
                                    .text_color(move || theme().destructive)
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    action_button("Cancel", false)
                                        .on_press(move || u_cancel.cancel_pairing()),
                                )
                                .child(
                                    action_button("Regenerate", true)
                                        .on_press(move || u_regen.regenerate_pairing()),
                                ),
                        ),
                ),
        )
        .into_element()
}

// ---------------------------------------------------------------------------
// Passcode modal
// ---------------------------------------------------------------------------

pub(crate) fn build_passcode_modal(ui: &Ui) -> AnyElement {
    let u_input = ui.clone();
    let u_draft = ui.clone();
    let u_submit = ui.clone();
    let u_err_cond = ui.clone();
    let u_err = ui.clone();
    let u_cancel = ui.clone();
    let u_dialog_cancel = ui.clone();
    let u_reconnect = ui.clone();
    // `nsh_base::dialog` is the core modal layer: it traps keyboard focus inside
    // the dialog, returns focus on close, and reports Escape/back via `on_cancel`.
    dialog()
        .label("Passcode required")
        .animation(ModalAnimation::Fade)
        .auto_focus(true)
        .close_on_escape(true)
        .on_cancel(move || u_dialog_cancel.cancel_passcode_modal())
        .child(
            overlay()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.55))
                .child(
                    view()
                        .w(px(400.0))
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(18.0))
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .child(
                            text("Passcode required")
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("The phone requires a passcode before it will share its camera. Enter it to reconnect.")
                                .text_size(px(12.5))
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(text_input(
                            input()
                                .value(move || u_draft.passcode_draft.get())
                                .placeholder("Passcode")
                                .masked(true)
                                .auto_focus(true)
                                .on_change(move |text: &str| {
                                    u_input.passcode_draft.set(text.to_owned());
                                })
                                .on_submit(move |_: &str| {
                                    u_submit.submit_passcode_modal();
                                }),
                        ))
                        .child(when(
                            move || u_err_cond.passcode_error.get().is_some(),
                            move || {
                                text(move || u_err.passcode_error.get().unwrap_or_default())
                                    .text_size(px(12.0))
                                    .text_color(move || theme().destructive)
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    action_button("Cancel", false)
                                        .on_press(move || u_cancel.cancel_passcode_modal()),
                                )
                                .child(
                                    action_button("Reconnect", true)
                                        .on_press(move || u_reconnect.submit_passcode_modal()),
                                ),
                        ),
                ),
        )
        .into_element()
}
