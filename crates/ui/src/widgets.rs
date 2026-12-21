//! Small nsh widget builders shared by the app layout.

use nsh_base::{
    button,
    theme,
    ButtonElement,
};
use nsh_core::{
    color::{
        rgb,
        Rgba,
    },
    prelude::*,
};
use phone_as_webcam_host::UiPhase;

/// Card container with a muted section title and consistent surface styling.
pub fn panel(title: &'static str) -> View {
    view()
        .flex_col()
        .flex_shrink_0()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(
            // P.A.W. eyebrow style: JetBrains Mono, medium, uppercase, tracked;
            // Graphite rather than Signal so the one accent stays an event.
            text(title)
                .font_family("JetBrains Mono")
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .uppercase()
                .letter_spacing(px(1.1))
                .text_color(move || theme().muted_foreground),
        )
}

/// Foreground text at 13 pt.
pub fn body_text(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(13.0))
        .text_color(move || theme().foreground)
}

/// Muted small text (hints, captions).
pub fn hint_text(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(11.5))
        .text_color(move || theme().muted_foreground)
}

/// Small field label: `JetBrains Mono`, uppercase, tracked (brand label rule).
pub fn field_label(label: &'static str) -> Text {
    text(label)
        .font_family("JetBrains Mono")
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .uppercase()
        .letter_spacing(px(0.9))
        .text_color(move || theme().muted_foreground)
}

/// Text-input styling matching the cards.
pub fn text_input(input: Input) -> Input {
    input
        .w_full()
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().background)
        .text_size(px(13.0))
        .text_color(move || theme().foreground)
}

/// Primary or secondary action button.
pub fn action_button(label: impl IntoReactive<SharedString>, primary: bool) -> ButtonElement {
    button()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(move || {
            if primary {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(
            text(label)
                .font_family("Space Grotesk")
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
}

/// Toggle button whose fill follows `is_on` (primary when on).
pub fn toggle_button<L, S>(label: L, is_on: S, on_press: impl Fn() + 'static) -> ButtonElement
where
    L: IntoReactive<SharedString>,
    S: Fn() -> bool + Copy + 'static,
{
    let bg_state = is_on;
    let fg_state = is_on;
    let selected_state = is_on;
    button()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .selected(selected_state)
        .border_1()
        .border_color(move || {
            if bg_state() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if bg_state() {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .on_press(on_press)
        .child(
            text(label)
                .font_family("Space Grotesk")
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if fg_state() {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
}

/// Status colour for each session phase, drawn from the P.A.W. palette:
/// Signal orange means "live"; the rest stay in the Ink/Paper/neutral family
/// (with an amber for in-progress and a deep red for errors).
pub fn phase_color(phase: UiPhase) -> Rgba {
    match phase {
        UiPhase::Idle | UiPhase::Ended => rgb(0x9c9c94),
        UiPhase::Connecting => rgb(0xc2820a),
        UiPhase::Connected => rgb(0x454540),
        UiPhase::Streaming => rgb(0xff4f1f),
        UiPhase::Error => rgb(0xb3261e),
    }
}
