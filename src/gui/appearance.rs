use std::rc::Rc;

use gpui_kit::base::{Radio, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Theme, ThemeColor, ThemeConfig, ThemeMode, ThemeRegistry,
    dialog::Confirm, h_flex, v_flex,
};
use gpui_kit::{
    App, Div, ElementId, Orientation, Role, SharedString, WeakEntity, Window, div, prelude::*,
    relative, rems,
};

use super::{Dashboard, Preferences, settings_dialog::heading};
use crate::config::Appearance;

impl Dashboard {
    pub(super) fn appearance_page(&self, view: WeakEntity<Self>, cx: &App) -> Div {
        let light = preview_colors(&self.preferences.palette(ThemeMode::Light, cx));
        let dark = preview_colors(&self.preferences.palette(ThemeMode::Dark, cx));
        let choices = [
            (
                "theme-light",
                "Light",
                Appearance::Light,
                mini_window(&light),
            ),
            ("theme-dark", "Dark", Appearance::Dark, mini_window(&dark)),
            (
                "theme-system",
                "Follow system",
                Appearance::System,
                split_window(&light, &dark),
            ),
        ];
        let modes = h_flex()
            .id("appearance-modes")
            .role(Role::RadioGroup)
            .aria_label("Appearance mode")
            .aria_orientation(Orientation::Horizontal)
            .flex_wrap()
            .gap_4()
            .children(choices.map(|(id, label, mode, preview)| {
                let view = view.clone();
                let selected = self.preferences.theme == mode;
                let radio = choice(id, label, selected, move |window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        let next = Preferences {
                            theme: mode,
                            ..view.preferences.clone()
                        };
                        view.change_preferences(next, window, cx);
                    });
                });
                mode_card(radio, label, selected, preview, cx)
            }));
        v_flex()
            .gap_6()
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        v_flex().gap_1().child(heading("Appearance mode")).child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child("Choose a light or dark appearance, or follow your system."),
                        ),
                    )
                    .child(modes),
            )
            .child(self.theme_section(ThemeMode::Light, view.clone(), cx))
            .child(self.theme_section(ThemeMode::Dark, view, cx))
    }

    fn theme_section(&self, mode: ThemeMode, view: WeakEntity<Self>, cx: &App) -> Div {
        let (id, title) = if mode.is_dark() {
            ("dark-themes", "Dark themes")
        } else {
            ("light-themes", "Light themes")
        };
        let selected = self.preferences.palette(mode, cx);
        let themes = ThemeRegistry::global(cx).sorted_themes();
        v_flex().gap_3().child(heading(title)).child(
            div()
                .id(id)
                .role(Role::RadioGroup)
                .aria_label(title)
                .aria_orientation(Orientation::Vertical)
                .flex()
                .flex_wrap()
                .gap_3()
                .children(
                    themes
                        .into_iter()
                        .filter(|theme| theme.mode == mode)
                        .map(|config| {
                            let name = config.name.clone();
                            let view = view.clone();
                            let checked = name == selected.name;
                            let radio = choice(
                                (ElementId::from("theme"), name.clone()),
                                name.clone(),
                                checked,
                                move |window, cx| {
                                    let _ = view.update(cx, |view, cx| {
                                        view.choose_palette(mode, &name, window, cx)
                                    });
                                },
                            );
                            theme_card(radio, config, checked, cx)
                        }),
                ),
        )
    }
}

// Tab moves through previews without writing preferences; activate with Space or Enter.
fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    select: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Radio {
    let activate = select.clone();
    Radio::new(id)
        .accessibility_label(label)
        .checked(selected)
        .v_flex()
        .min_w_0()
        .max_w_full()
        .gap_2()
        .cursor_default()
        .on_change(move |_, _, window, cx| select(window, cx))
        .on_action(move |_: &Confirm, window, cx| {
            cx.stop_propagation();
            if !selected {
                activate(window, cx);
            }
        })
}

fn preview_colors(config: &Rc<ThemeConfig>) -> ThemeColor {
    let base = if config.mode.is_dark() {
        ThemeColor::dark()
    } else {
        ThemeColor::light()
    };
    let mut preview = Theme::from(base.as_ref());
    preview.apply_config(config);
    preview.colors
}

fn mini_window(colors: &ThemeColor) -> Div {
    let dot = |color| div().size_1().rounded_full().bg(color);
    div().size_full().flex_none().p_2().bg(colors.muted).child(
        v_flex()
            .size_full()
            .rounded_sm()
            .overflow_hidden()
            .bg(colors.background)
            .child(
                h_flex()
                    .h_3()
                    .flex_none()
                    .px_1()
                    .gap_0p5()
                    .bg(colors.title_bar)
                    .child(dot(colors.danger))
                    .child(dot(colors.warning))
                    .child(dot(colors.success)),
            )
            .child(
                v_flex()
                    .p_1p5()
                    .gap_1()
                    .child(div().w_10().h_1().rounded_full().bg(colors.primary))
                    .child(
                        div()
                            .w_16()
                            .max_w_full()
                            .h_1()
                            .rounded_full()
                            .bg(colors.foreground.opacity(0.35)),
                    )
                    .child(
                        div()
                            .w_12()
                            .max_w_full()
                            .h_1()
                            .rounded_full()
                            .bg(colors.foreground.opacity(0.2)),
                    ),
            ),
    )
}

fn split_window(light: &ThemeColor, dark: &ThemeColor) -> Div {
    let half = || h_flex().flex_1().min_w_0().h_full().overflow_hidden();
    h_flex()
        .size_full()
        .child(half().child(mini_window(light).w(relative(2.))))
        .child(
            half()
                .justify_end()
                .child(mini_window(dark).w(relative(2.))),
        )
}

fn mode_card(radio: Radio, label: &'static str, selected: bool, preview: Div, cx: &App) -> Radio {
    let theme = cx.theme();
    let indicator = h_flex()
        .size_3()
        .flex_none()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(if selected {
            theme.primary
        } else {
            theme.muted_foreground
        })
        .when(selected, |dot| {
            dot.child(div().size_1().rounded_full().bg(theme.primary))
        });
    radio
        .items_center()
        .w(rems(9.))
        .p_1()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border.opacity(0.))
        .hover(|style| style.bg(theme.muted))
        .active(|style| style.bg(theme.accent))
        .focus_visible(|style| style.border_color(theme.primary))
        .child(
            h_flex()
                .w_full()
                .h_20()
                .rounded(theme.radius)
                .overflow_hidden()
                .border_2()
                .border_color(if selected {
                    theme.primary
                } else {
                    theme.border
                })
                .child(preview),
        )
        .child(h_flex().gap_2().child(indicator).child(label))
}

fn theme_card(radio: Radio, config: &Rc<ThemeConfig>, selected: bool, cx: &App) -> Radio {
    let theme = cx.theme();
    let colors = preview_colors(config);
    let mode = if config.mode.is_dark() {
        "Dark"
    } else {
        "Light"
    };
    let swatch = v_flex()
        .h_16()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1()
        .rounded(theme.radius)
        .overflow_hidden()
        .bg(colors.background)
        .child(div().w_10().h_1().rounded_full().bg(colors.primary))
        .child(
            div()
                .w_20()
                .max_w_full()
                .h_1()
                .rounded_full()
                .bg(colors.foreground.opacity(0.7)),
        )
        .child(
            div()
                .w_12()
                .max_w_full()
                .h_1()
                .rounded_full()
                .bg(colors.foreground.opacity(0.4)),
        );
    radio
        .w(rems(10.))
        .h(rems(9.))
        .p_2()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(if selected {
            theme.primary
        } else {
            theme.border
        })
        .bg(theme.group_box)
        .hover(|style| {
            style.border_color(if selected {
                theme.primary
            } else {
                theme.muted_foreground
            })
        })
        .active(|style| style.bg(theme.accent))
        .focus_visible(|style| style.border_color(theme.primary).bg(theme.muted))
        .child(swatch)
        .child(
            h_flex()
                .items_start()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_10()
                        .line_clamp(2)
                        .child(config.name.clone()),
                )
                .child(
                    v_flex()
                        .items_end()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(mode)
                        .when(selected, |label| {
                            label.child(
                                Icon::new(IconName::Check)
                                    .size_3()
                                    .text_color(theme.primary),
                            )
                        }),
                ),
        )
}
