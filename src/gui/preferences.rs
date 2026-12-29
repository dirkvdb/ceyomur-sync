use super::settings_dialog::heading;
use super::{Action, Config, Dashboard, Preferences};
use crate::config::Appearance;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Sizable, Theme, ThemeConfig, ThemeMode,
    ThemeRegistry, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::ScrollableElement,
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{App, Context, SharedString, TestSupportExt, WeakEntity, Window, div, prelude::*};
use std::rc::Rc;

pub(super) fn load_themes(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for content in super::bundled_themes::THEMES {
        if let Err(error) = registry.load_themes_from_str(content) {
            log::warn!("Couldn’t load bundled theme: {error}");
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Page {
    Connections,
    Library,
    #[default]
    Appearance,
    About,
}

impl Page {
    fn details(self) -> (&'static str, &'static str, AssetIcon) {
        match self {
            Self::Connections => ("settings-connections", "Connections", AssetIcon::Network),
            Self::Library => ("settings-library", "Library", AssetIcon::FolderOpen),
            Self::Appearance => ("settings-appearance", "Appearance", AssetIcon::Palette),
            Self::About => ("settings-about", "About", AssetIcon::Info),
        }
    }
}

impl Preferences {
    pub(super) fn palette(&self, mode: ThemeMode, cx: &App) -> Rc<ThemeConfig> {
        let registry = ThemeRegistry::global(cx);
        let name = match mode {
            ThemeMode::Light => &self.light_theme,
            ThemeMode::Dark => &self.dark_theme,
        };
        name.as_ref()
            .and_then(|name| registry.themes().get(&SharedString::from(name.clone())))
            .filter(|theme| theme.mode == mode)
            .unwrap_or_else(|| &registry.default_themes()[&mode])
            .clone()
    }

    fn apply(&self, window: &Window, cx: &mut App) {
        let mode = match self.theme {
            Appearance::System => window.appearance().into(),
            Appearance::Light => ThemeMode::Light,
            Appearance::Dark => ThemeMode::Dark,
        };
        let palette = self.palette(mode, cx);
        Theme::update(cx, |theme| {
            // Some bundles disable shadows; others leave the setting unspecified.
            theme.shadow = Theme::default().shadow;
            theme.apply_config(&palette);
        });
    }

    pub(super) fn startup_action(&self) -> Action {
        if self.autoconnect {
            Action::Connect
        } else {
            Action::Local
        }
    }
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
fn bundled_palettes_resolve_by_mode(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        load_themes(cx);
        let mut preferences = Preferences {
            light_theme: Some("Gruvbox Light".into()),
            dark_theme: Some("Tokyo Night".into()),
            ..Default::default()
        };
        assert_eq!(
            preferences.palette(ThemeMode::Light, cx).name.as_str(),
            "Gruvbox Light"
        );
        assert_eq!(
            preferences.palette(ThemeMode::Dark, cx).name.as_str(),
            "Tokyo Night"
        );
        preferences.light_theme = preferences.dark_theme.take();
        preferences.dark_theme = Some("Removed theme".into());
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            assert!(Rc::ptr_eq(
                &preferences.palette(mode, cx),
                &ThemeRegistry::global(cx).default_themes()[&mode]
            ));
        }
    });
}

#[cfg(all(test, feature = "gui-test"))]
#[gpui_kit::test]
async fn settings_keep_navigation_visible_while_scrolling_themes(
    cx: &mut gpui_kit::TestAppContext,
) {
    use clap::Parser;
    use gpui_kit::{
        Bounds, ScrollDelta, WindowBounds, WindowOptions, point, px, size, test::TestWindowExt,
    };
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::init(cx);
            load_themes(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(860.), px(560.)),
                    cx,
                ))),
                ..gpui_kit::component::TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |_, cx| {
                cx.new(|_| Dashboard {
                    args: crate::Args::parse_from(["test"]),
                    activity: Default::default(),
                    events: async_channel::unbounded().0,
                    camera: "Test camera".into(),
                    preferences: Default::default(),
                    page: Default::default(),
                    preference_error: None,
                    library: Default::default(),
                    settings: Vec::new(),
                    panel: Default::default(),
                })
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_connection_toggle(window, &view, cx);
        let dot = window.find("connection-indicator").bounds();
        assert!(window.try_find("change-folder").is_none());
        assert!(window.try_find("destination-path").is_none());
        assert!(dot.right() <= window.find("app-settings").bounds().left());
        window.click("app-settings", cx);
        let navigation = window.find("settings-appearance").bounds();
        let light = window.find("theme-light").bounds();
        assert!(navigation.right() < light.left());
        assert_eq!(light.top(), window.find("theme-system").bounds().top());
        assert_eq!(window.find("theme-system").selected(), Some(true));
        window.scroll("theme-light", ScrollDelta::Lines(point(0., -200.)), cx);
        window.render_frame(cx);
        assert_eq!(navigation, window.find("settings-appearance").bounds());
        let last = (
            gpui_kit::ElementId::from("theme"),
            SharedString::from("Twilight"),
        );
        assert!(window.find(last).bounds().bottom() <= window.viewport_size().height);
        window.click("settings-connections", cx);
        assert!(view.read(cx).page == Page::Connections);
        assert_eq!(window.find("autoconnect").checked(), Some(false));
        window.click("settings-library", cx);
        assert!(window.find("destination-path").visible());
        assert!(window.find("change-folder").visible());
        assert_settings_alignment(window, cx);
        window.press("escape", cx);
    })
    .unwrap();
}

#[cfg(all(test, feature = "gui-test"))]
fn assert_connection_toggle(window: &mut Window, view: &gpui_kit::Entity<Dashboard>, cx: &mut App) {
    use super::{Event, activity::Connection};
    use gpui_kit::test::TestWindowExt;

    let id = "camera-connection";
    let connect = window.find(id);
    assert_eq!(connect.label(), Some("Connect camera"));
    assert!(window.find("camera-menu").bounds().right() <= connect.bounds().left());
    assert!(connect.bounds().right() <= window.find("connection-indicator").bounds().left());

    let (session, jobs) = async_channel::unbounded();
    view.update(cx, |view, cx| {
        view.activity.begin(Action::Connect.label());
        view.receive(Event::Connection(Connection::Connected));
        view.receive(Event::Session(session));
        view.receive(Event::Done(Ok("Camera ready".into())));
        cx.notify();
    });
    window.render_frame(cx);
    assert_eq!(window.find(id).label(), Some("Disconnect camera"));
    window.click(id, cx);
    assert!(jobs.is_closed());
    assert_eq!(window.find(id).disabled(), Some(true));
    view.update(cx, |view, cx| {
        view.receive(Event::Connection(Connection::Idle));
        view.receive(Event::Done(Ok("Camera disconnected".into())));
        cx.notify();
    });
    window.render_frame(cx);
    assert_eq!(window.find(id).label(), Some("Connect camera"));
    assert_ne!(window.find(id).disabled(), Some(true));
}

#[cfg(all(test, feature = "gui-test"))]
fn assert_settings_alignment(window: &mut Window, cx: &mut App) {
    use gpui_kit::{px, test::TestWindowExt};
    let rows = [
        "settings-connections",
        "settings-library",
        "settings-appearance",
        "settings-about",
    ];
    for font_size in [16., 20.] {
        Theme::update(cx, |theme| theme.font_size = px(font_size));
        window.render_frame(cx);
        for selected in rows {
            window.click(selected, cx);
            if selected == "settings-connections" {
                let panel = window.find("preferences-panel").bounds();
                let switch = window.find("autoconnect").bounds();
                assert_eq!(switch.right(), panel.right() - window.rem_size());
            }
            let inset = window.rem_size() * 0.5;
            let left = window.find("settings-connections").bounds().left();
            for id in rows {
                let icon = window.find(format!("{id}-icon")).bounds();
                let label = window.find(format!("{id}-label")).bounds();
                assert_eq!(icon.left(), left + inset, "{id} icon");
                assert_eq!(label.left(), left + inset * 4., "{id} label");
            }
        }
    }
}

#[test]
fn startup_connects_only_when_enabled() {
    let mut preferences = Preferences::default();
    assert!(preferences.startup_action() == Action::Local);
    preferences.autoconnect = true;
    assert!(preferences.startup_action() == Action::Connect);
}

impl Dashboard {
    pub(super) fn initialize_preferences(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.apply(window, cx);
        cx.observe_window_appearance(window, |view, window, cx| {
            if view.preferences.theme == Appearance::System {
                view.preferences.apply(window, cx);
            }
        })
        .detach();
    }

    pub(super) fn change_preferences(
        &mut self,
        next: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.save_preferences(next) {
            self.preferences.apply(window, cx);
        }
        cx.notify();
    }

    pub(super) fn save_preferences(&mut self, next: Preferences) -> bool {
        match Config::update(|config| config.desktop = next.clone()) {
            Ok(_) => {
                self.preferences = next;
                self.preference_error = None;
                true
            }
            Err(error) => {
                self.preference_error = Some(format!("Couldn’t save app settings: {error:#}"));
                false
            }
        }
    }

    pub(super) fn open_preferences(view: WeakEntity<Self>, window: &mut Window, cx: &mut App) {
        window.open_dialog(cx, move |dialog, window, _| {
            let Some(view) = view.upgrade() else {
                return dialog;
            };
            let size = window.viewport_size();
            dialog
                .centered()
                .overlay_closable(false)
                .width((size.width * 0.94).min(window.rem_size() * 64.))
                .h(size.height * 0.88)
                .p_3()
                .pb_0()
                .title("Settings")
                .content(move |content, _, cx| {
                    content
                        .min_h_0()
                        .p_0()
                        .overflow_hidden()
                        .child(view.read(cx).preference_fields(view.downgrade(), cx))
                })
        });
    }

    pub(super) fn choose_palette(
        &mut self,
        mode: ThemeMode,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.preferences.clone();
        match mode {
            ThemeMode::Light => next.light_theme = Some(name.to_owned()),
            ThemeMode::Dark => next.dark_theme = Some(name.to_owned()),
        }
        self.change_preferences(next, window, cx);
    }

    fn navigation(&self, view: WeakEntity<Self>, cx: &App) -> impl IntoElement + use<> {
        v_flex()
            .w_48()
            .flex_none()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().border)
            .p_2()
            .children(
                [
                    Page::Connections,
                    Page::Library,
                    Page::Appearance,
                    Page::About,
                ]
                .map(|page| {
                    let (id, title, icon) = page.details();
                    let view = view.clone();
                    Button::new(id)
                        .small()
                        .w_full()
                        .justify_start()
                        .ghost()
                        .when(self.page == page, |button| button.secondary())
                        .accessibility_label(title)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div()
                                        .id(format!("{id}-icon"))
                                        .test_support()
                                        .size_4()
                                        .flex_none()
                                        .child(Icon::new(icon).size_4()),
                                )
                                .child(
                                    div()
                                        .id(format!("{id}-label"))
                                        .test_support()
                                        .min_w_0()
                                        .text_ellipsis()
                                        .child(title),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.page = page;
                                cx.notify();
                            });
                        })
                }),
            )
    }

    fn preference_fields(&self, view: WeakEntity<Self>, cx: &App) -> impl IntoElement + use<> {
        let (id, title, _) = self.page.details();
        let body = match self.page {
            Page::Connections => self
                .connection_preferences(view.clone(), cx)
                .into_any_element(),
            Page::Library => self
                .library_preferences(view.clone(), cx)
                .into_any_element(),
            Page::Appearance => self.appearance_page(view.clone(), cx).into_any_element(),
            Page::About => v_flex()
                .gap_1()
                .child(heading("Ceyomur Sync"))
                .child(format!("Version {}", env!("CARGO_PKG_VERSION")))
                .child("Browse and sync recordings from a Ceyomur CY95 trail camera.")
                .into_any_element(),
        };
        h_flex()
            .items_stretch()
            .flex_1()
            .min_h_0()
            .text_sm()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(self.navigation(view, cx))
            .child(
                v_flex()
                    .id("preferences-panel")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .p_4()
                            .flex_none()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(title),
                    )
                    .when_some(self.preference_error.as_ref(), |panel, error| {
                        panel.child(
                            div()
                                .px_4()
                                .pt_2()
                                .text_color(cx.theme().danger)
                                .child(error.clone()),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .id((gpui_kit::ElementId::from("page-scroll"), id))
                            .child(div().px_4().py_6().child(body)),
                    ),
            )
    }

    fn library_preferences(&self, view: WeakEntity<Self>, cx: &App) -> impl IntoElement + use<> {
        let path = self.args.output.display().to_string();
        let browse = Button::new("change-folder")
            .small()
            .icon(IconName::FolderOpen)
            .label(Action::Browse.label())
            .disabled(self.activity.busy)
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |view, cx| view.start(Action::Browse, cx));
            });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_4()
                    .child(heading("Destination").flex_1().min_w_0())
                    .child(browse),
            )
            .child(
                div()
                    .id("destination-path")
                    .test_support()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(path.clone())
                    .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)),
            )
    }

    fn connection_preferences(&self, view: WeakEntity<Self>, cx: &App) -> impl IntoElement + use<> {
        let autoconnect = Switch::new("autoconnect")
            .accessibility_label("Connect on startup")
            .checked(self.preferences.autoconnect)
            .on_change(move |enabled, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.change_preferences(
                        Preferences {
                            autoconnect: *enabled,
                            ..view.preferences.clone()
                        },
                        window,
                        cx,
                    );
                });
            });
        let startup = v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_4()
                    .child(heading("Connect on startup").flex_1().min_w_0())
                    .child(autoconnect),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Join camera Wi-Fi and preview recordings until you disconnect. Recordings won’t be downloaded."),
            );
        v_flex()
            .gap_6()
            .child(
                v_flex()
                    .gap_1()
                    .child(heading("CY95"))
                    .child(self.camera.clone()),
            )
            .child(startup)
    }
}
