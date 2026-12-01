use super::*;
use gpui_kit::base::{POPUP_PRIORITY, Positioner};

pub(super) struct Menu {
    position: Point<Pixels>,
    highlighted: bool,
}

impl Today {
    pub(super) fn show_menu(
        &mut self,
        key: &str,
        position: Point<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing {
            return;
        }
        self.show(key, true, win, cx);
        self.popup.as_mut().unwrap().menu = Some(Menu {
            position,
            highlighted: win.last_input_was_keyboard(),
        });
    }

    fn rename(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = &self.popup else { return };
        let Some(app) = self
            .summary()
            .and_then(|d| d.apps.iter().find(|a| a.key == popup.key))
        else {
            return;
        };
        let placeholder = self.label("mapping.quickRenamePlaceholder");
        let input = cx.new(|cx| {
            InputState::new(win, cx)
                .default_value(app.name.clone())
                .placeholder(placeholder.clone())
                .validate(|s, _| s.encode_utf16().count() <= 80)
        });
        input.update(cx, |v, cx| {
            v.set_accessibility(
                InputAccessibility::new(Some(Role::TextInput)).with_label(Some(placeholder.into())),
            );
            v.focus(win, cx);
            v.select_all(win, cx);
        });
        cx.subscribe_in(
            &input,
            win,
            |this, _, event: &InputEvent, win, cx| match event {
                InputEvent::PressEnter { .. } => this.save_name(win, cx),
                _ => cx.notify(),
            },
        )
        .detach();
        let popup = self.popup.as_mut().unwrap();
        popup.menu = None;
        popup.name = Some(input);
        cx.notify();
    }

    fn menu_key(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "up" | "down" | "home" | "end" => {
                if let Some(menu) = self.popup.as_mut().and_then(|p| p.menu.as_mut()) {
                    menu.highlighted = true;
                    cx.notify();
                }
            }
            "escape" | "tab" => self.dismiss(win, cx),
            "enter" | "space" => self.rename(win, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn context_menu(
        &self,
        popup: &Popup,
        app: &AppUsage,
        colors: Palette,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = popup.menu.as_ref()?;
        let rename_label = self.label("mapping.quickRename");
        let root_width = quietpro::menu_width(win, &rename_label, false);
        let rename = quietpro::menu_item("rename", rename_label, menu.highlighted, false, colors)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if let Some(menu) = this.popup.as_mut().and_then(|p| p.menu.as_mut()) {
                    menu.highlighted = *hovered;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _, win, cx| this.rename(win, cx)))
            .on_a11y_action(AccessibleAction::Click, {
                let view = cx.weak_entity();
                move |_, win, cx| {
                    let _ = view.update(cx, |this, cx| this.rename(win, cx));
                }
            });
        let root = quietpro::menu_surface(
            "app-context-menu",
            format_text(
                self.client.locale.get(),
                "mapping.quickMenuLabel",
                &[("label", app.name.clone())],
            ),
            root_width,
            colors,
        )
        .track_focus(&popup.focus)
        .on_key_down(cx.listener(Self::menu_key))
        .on_mouse_down_out(cx.listener(|this, _, win, cx| this.dismiss(win, cx)))
        .child(rename);
        Some(
            div().absolute().child(
                deferred(
                    Positioner::corner(Anchor::TopLeft, menu.position)
                        .margin(px(8.))
                        .occlude()
                        .child(root),
                )
                .with_priority(POPUP_PRIORITY),
            ),
        )
    }
}
