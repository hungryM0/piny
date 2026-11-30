use super::*;
use gpui_kit::base::input::{InputAccessibility, InputEvent, InputState};

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Field {
    Url,
    Machine,
    RemoteToken,
}
use Field::*;

impl Field {
    fn label(self) -> &'static str {
        match self {
            Url => "settings.remoteStatusBridgeUrlLabel",
            Machine => "settings.remoteStatusBridgeMachineIdLabel",
            RemoteToken => "settings.remoteStatusBridgeTokenLabel",
        }
    }
    fn secret(self) -> bool {
        matches!(self, Machine | RemoteToken)
    }
}
const FIELDS: [Field; 3] = [Url, Machine, RemoteToken];

pub(super) struct ServiceFields {
    inputs: [Entity<InputState>; 3],
    revealed: [bool; 3],
}

impl ServiceFields {
    pub(super) fn set_busy(&self, busy: bool, cx: &mut Context<Settings>) {
        for field in &self.inputs {
            field.update(cx, |input, cx| input.set_disabled(busy, cx));
        }
    }
    pub(super) fn new(win: &mut Window, cx: &mut Context<Settings>) -> Self {
        let inputs = FIELDS.map(|field| {
            let input = cx.new(|cx| {
                let mut input = InputState::new(win, cx).masked(field.secret());
                input.set_readonly(field == Machine, cx);
                input
            });
            cx.subscribe(&input, move |s, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                    cx.notify();
                }
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let Some(p) = &mut s.draft else { return };
                let value = input.read(cx).value().to_string();
                match field {
                    RemoteToken => p.remote.token = value.trim().into(),
                    Url => p.remote.url = value.trim().into(),
                    Machine => return,
                }
                cx.notify();
            })
            .detach();
            input
        });
        Self {
            inputs,
            revealed: [false; 3],
        }
    }
    pub(super) fn reset(
        &mut self,
        p: &AppPreferences,
        win: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        self.revealed.fill(false);
        self.set_locale(p.locale, cx);
        for (field, value) in FIELDS.into_iter().zip([
            p.remote.url.clone(),
            p.remote.machine_id.clone(),
            p.remote.token.clone(),
        ]) {
            self.inputs[field as usize].update(cx, |i, cx| {
                i.set_value(value, win, cx);
                i.set_masked(field.secret(), win, cx);
            });
        }
    }
    pub(super) fn set_locale(&self, locale: Locale, cx: &mut Context<Settings>) {
        for field in FIELDS {
            self.inputs[field as usize].update(cx, |input, _| {
                input.set_accessibility(
                    InputAccessibility::new(Some(Role::TextInput))
                        .with_label(Some(text(locale, field.label()).into())),
                );
            });
        }
    }
}

impl Settings {
    pub(super) fn generate_token(
        &mut self,
        field: Field,
        reveal: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use std::fmt::Write;
        let mut bytes = [0u8; 24];
        if getrandom::fill(&mut bytes).is_err() {
            self.failure = Some(Failure::Token { field, reveal });
            cx.notify();
            return;
        }
        if matches!(self.failure, Some(Failure::Token { .. })) {
            self.failure = None;
        }
        let mut token = String::with_capacity(48);
        for byte in bytes {
            write!(token, "{byte:02x}").unwrap();
        }
        let Some(p) = self.draft.as_mut() else { return };
        match field {
            RemoteToken => p.remote.token.clone_from(&token),
            _ => return,
        }
        self.services.revealed[field as usize] = reveal;
        self.services.inputs[field as usize].update(cx, |i, cx| {
            i.set_value(token, win, cx);
            i.set_masked(!reveal, win, cx);
        });
        cx.notify();
    }
    fn service_field(&self, field: Field, c: quietpro::Palette, cx: &Context<Self>) -> Div {
        let tr = |k| text(self.client.locale.get(), k);
        let idx = field as usize;
        let prefs = self.draft.as_ref().expect("settings loaded");
        let error = match field {
            RemoteToken if prefs.remote.token.is_empty() => Some("settings.serviceTokenRequired"),
            _ => None,
        };
        let mut input =
            quietpro::TextInput::new(("service-input", idx), &self.services.inputs[idx], c)
                .fixed_mask()
                .disabled(self.busy())
                .invalid(error.is_some());
        if field == RemoteToken {
            input = input.suffix(
                IconControl::new(
                    SharedString::from(format!("generate-{idx}")),
                    tr("accessibility.settings.generateServiceToken"),
                    Icon::Dices,
                )
                .with_tooltip()
                .disabled(self.busy())
                .action(
                    c,
                    cx.listener(move |s, _, win, cx| s.generate_token(field, true, win, cx)),
                ),
            );
        }
        if field.secret() {
            let key = match (field == Machine, self.services.revealed[idx]) {
                (true, true) => "accessibility.settings.hideRemoteMachineId",
                (true, false) => "accessibility.settings.showRemoteMachineId",
                (false, true) => "accessibility.settings.hideServiceToken",
                (false, false) => "accessibility.settings.showServiceToken",
            };
            input = input.suffix(
                IconControl::new(
                    SharedString::from(format!("reveal-{idx}")),
                    tr(key),
                    if self.services.revealed[idx] {
                        Icon::EyeOff
                    } else {
                        Icon::Eye
                    },
                )
                .with_tooltip()
                .disabled(self.busy())
                .action(
                    c,
                    cx.listener(move |s, _, win, cx| {
                        let visible = !s.services.revealed[idx];
                        s.services.revealed[idx] = visible;
                        s.services.inputs[idx].update(cx, |i, cx| {
                            i.set_masked(!visible, win, cx);
                            // The eye owns focus; show the new representation from its start
                            // without changing the stored selection or the field value.
                            i.set_scroll_offset(point(px(0.), px(0.)), cx);
                        });
                        cx.notify();
                    }),
                ),
            );
        }
        let row = settings_row()
            .gap(px(8.))
            .child(
                settings_row_label(tr(field.label()))
                    .font_weight(FontWeight::BOLD)
                    .id(("service-field-label", idx))
                    .w(px(84.))
                    .flex_none(),
            )
            .child(input);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(row)
            .when_some(error, |d, key| {
                d.child(
                    label(tr(key))
                        .text_color(c.danger)
                        .pb(px(8.))
                        .id(("service-error", idx))
                        .role(Role::Status)
                        .aria_label(tr(key)),
                )
            })
    }
    pub(super) fn service_panel(
        &self,
        c: quietpro::Palette,
        page_width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let tr = |k| text(self.client.locale.get(), k);
        let p = self.draft.as_ref().expect("settings loaded");
        let panel = content_card(c.border, c.panel)
            .flex_none()
            .gap(px(CARD_TITLE_GAP))
            .child(settings_title(
                c,
                Icon::Server,
                tr("settings.servicesTitle"),
            ));
        let title = "settings.remoteStatusBridgeTitle";
        let enabled = p.remote.enabled;
        let view = cx.weak_entity();
        let switch = quietpro::switch_control(
            title,
            tr(title),
            enabled,
            !self.busy(),
            c,
            move |on, _, win, cx| {
                let _ = view.update(cx, |s, cx| {
                    let Some(p) = s.draft.as_mut() else { return };
                    p.remote.enabled = on;
                    let empty = p.remote.token.is_empty();
                    if on && empty {
                        s.generate_token(RemoteToken, false, win, cx);
                    }

                    cx.notify();
                });
            },
        );
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(quietpro::group_heading(tr(title)).text_color(c.secondary));

        let mut group = div()
            .flex()
            .flex_col()
            .gap(px(SUBHEADING_GAP))
            .child(header.child(div().flex_1()).child(switch));
        if enabled {
            let left = self.service_field(Machine, c, cx);
            let right = self.service_field(RemoteToken, c, cx);
            let pair = if page_width >= px(680.) {
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(left.flex_initial().w(relative(0.4)))
                    .child(vertical_divider(c))
                    .child(right.flex_1())
            } else {
                div()
                    .flex()
                    .flex_col()
                    .child(left)
                    .child(line_above(right, c, 0.))
            };
            let card = settings_rows_card(c)
                .child(self.service_field(Url, c, cx))
                .child(line_above(pair, c, 0.));
            group = group.child(card);
        }
        panel.child(group)
    }
}
