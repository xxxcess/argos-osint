//! Workstation settings presented over the current native destination.

use fleetworks_contracts::embedded_resources::ResourcePreset;
use fleetworks_workstation::native::BackendKind;
use rune::Cx;
use rune::El;
use rune::Icon;
use rune::LiveRegion;
use rune::ScrollSpec;
use rune_kit::Kit;
use rune_kit::SegmentedControl;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::resource_settings::Resource;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views;

pub(crate) const PRODUCT_NAME: &str = "Fleetworks Venture";

/// The selected section in the workstation settings dialog.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SettingsSection {
    #[default]
    General,
    Appearance,
    Workstation,
    Resources,
    Applications,
}

impl SettingsSection {
    pub(crate) const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Workstation,
        Self::Resources,
        Self::Applications,
    ];
    const FALLBACK: [Self; 2] = [Self::General, Self::Resources];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Workstation => "Workstation",
            Self::Resources => "Computer",
            Self::Applications => "Applications",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::General => "settings-category-general",
            Self::Appearance => "settings-category-appearance",
            Self::Workstation => "settings-category-workstation",
            Self::Resources => "settings-category-resources",
            Self::Applications => "settings-category-applications",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Resources | Self::Workstation => &icons::WORKSTATION,
            _ => &icons::SETTINGS,
        }
    }

    fn summary(self) -> Option<&'static str> {
        match self {
            Self::General => Some("About and workstation readiness"),
            _ => None,
        }
    }
}

impl State {
    pub(crate) fn settings_modal_open(&self) -> bool {
        self.settings_open && !self.settings_window.installed()
    }

    pub(crate) fn connection_setup_active(&self) -> bool {
        self.setup_gateway || self.settings_window.owns_pairing(self.connection.epoch)
    }

    pub(crate) fn open_workstation_settings(&mut self) {
        if self.has_active_confirmation() {
            return;
        }
        self.settings_open = true;
        self.select_settings_section(self.settings_section);
        self.publish_settings_window();
        self.settings_window
            .open(self.settings_section, false, None);
    }

    pub(crate) fn close_workstation_settings(&mut self) {
        self.settings_open = false;
        self.settings_window.close();
    }

    pub(crate) fn select_settings_section(&mut self, section: SettingsSection) {
        self.settings_section = section;
        if section == SettingsSection::Resources && !self.resource_settings.saving {
            self.read_resource_settings();
        }
    }

    pub(crate) fn open_computer_settings(&mut self) {
        self.open_workstation_settings_at("settings-secondary-resources");
    }

    pub(crate) fn open_assistant_settings(&mut self) {
        self.open_workstation_settings_at("settings-secondary-assistant");
    }

    fn open_workstation_settings_at(&mut self, key: &'static str) {
        self.settings_open = true;
        self.select_settings_section(SettingsSection::Resources);
        self.publish_settings_window();
        self.settings_window
            .open(SettingsSection::Resources, false, Some(key));
    }

    /// Open Settings in the synthetic review session.
    pub fn fixture_show_workstation_settings(&mut self) {
        if self.fixture {
            self.settings_section = SettingsSection::General;
            self.settings_open = true;
        }
    }

    /// Open the Computer section in the synthetic review session.
    #[doc(hidden)]
    pub fn fixture_show_resource_settings(&mut self) {
        if self.fixture {
            self.backend_kind = BackendKind::Local;
            self.settings_section = SettingsSection::Resources;
            self.settings_open = true;
        }
    }
}

fn setting_row(label: &str, detail: impl Into<String>, trailing: Option<El>, kit: &Kit) -> El {
    rune::row()
        .w_full()
        .min_w(0.0)
        .min_h(54.0)
        .px(12.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    rune::text(label)
                        .font(kit.ty.ui_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY))
                        .wrap(),
                )
                .child(
                    rune::text(detail.into())
                        .font(kit.ty.small)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .wrap_anywhere(),
                ),
        )
        .children(trailing)
}

fn setting_divider() -> El {
    rune::el()
        .w_full()
        .h(1.0)
        .fill(theme::divider())
        .a11y_hidden()
}

fn setting_group(title: &str, body: El, preferences: ViewPreferences, kit: &Kit) -> El {
    rune::col()
        .w_full()
        .gap(8.0)
        .child(
            rune::text(title)
                .font(kit.ty.small_medium)
                .color(theme::hex(theme::TEXT_SECONDARY)),
        )
        .child(material::glass_panel(
            body.w_full().radius(8.0).clip_rounded(8.0),
            preferences,
        ))
}

fn readiness_action(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let pointer = (!preferences.matte()).then_some(&state.pointer_offset);
    ActionButton::new("Open")
        .key("settings-readiness-open")
        .finish(MetalFinish::ObsidianPill)
        .on_press(|state: &mut State| {
            state.close_workstation_settings();
            state.navigate(Page::Workstation);
        })
        .build(kit, preferences, pointer)
}

fn resource_settings(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let text = |value: &str| {
        rune::text(value)
            .font(kit.ty.small)
            .color(theme::hex(theme::TEXT_MUTED))
            .wrap()
    };
    if !state.is_local_backend() {
        return text("Your operator manages Distributed limits.");
    }
    let settings = &state.resource_settings;
    let saved = settings.displayed(state.fixture);
    let live = state.live_resource_status();
    let mut controls = rune::col().w_full();
    let labels = ResourcePreset::ALL.map(|preset| format!("{}%", preset.percent()));
    for (index, resource) in Resource::ALL.into_iter().enumerate() {
        if index != 0 {
            controls = controls.child(setting_divider());
        }
        let selected = saved.and_then(|saved| {
            ResourcePreset::ALL
                .iter()
                .position(|&preset| preset == resource.selected(saved))
        });
        let mut options = SegmentedControl::new(&labels, selected)
            .label(resource.label())
            .fit()
            .on_pick(move |state: &mut State, index, _| {
                if let Some(&preset) = ResourcePreset::ALL.get(index) {
                    state.save_resource_setting(resource, preset);
                }
            });
        if saved.is_none() || settings.saving {
            for index in 0..ResourcePreset::ALL.len() {
                options = options.segment_state(index, rune_kit::State::Disabled);
            }
        }
        controls = controls.child(
            rune::row()
                .w_full()
                .min_h(54.0)
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            rune::text(resource.label())
                                .font(kit.ty.ui_medium)
                                .color(theme::hex(theme::TEXT_PRIMARY))
                                .a11y_hidden(),
                        )
                        .children(live.and_then(|live| {
                            let effective = resource.selected(live.effective);
                            saved
                                .filter(|saved| resource.selected(*saved) != effective)
                                .map(|_| {
                                    rune::text(format!("In use {}%", effective.percent()))
                                        .font(kit.ty.small)
                                        .color(theme::hex(theme::TEXT_MUTED))
                                        .wrap()
                                })
                        })),
                )
                .child(options.build(kit).key(resource.key())),
        );
    }
    let live_summary = if state.live_resource_status_failed() {
        "Live limits unavailable"
    } else if let Some(live) = live {
        if !live.preferences_available {
            "Could not apply saved limits"
        } else if saved.is_some_and(|saved| saved != live.desired) {
            "Waiting for Embedded to read saved limits…"
        } else if live.applying() {
            "Applying at next checkpoint"
        } else if !live.effective_capacity.memory_measured || !live.effective_capacity.disk_measured
        {
            "Some resource measurements are unavailable"
        } else {
            "Limits apply at safe checkpoints while Embedded runs."
        }
    } else if state.can_read_live_resource_settings() {
        "Reading live limits…"
    } else {
        "Changes apply when Embedded next starts."
    };
    let mut body = rune::col()
        .w_full()
        .gap(12.0)
        .child(
            text(live_summary)
                .key("settings-resources-effective-state")
                .role("status")
                .live_region(LiveRegion::Polite),
        )
        .child(material::glass_panel(
            controls.radius(8.0).clip_rounded(8.0),
            preferences,
        ));
    if let Some(live) = live {
        let budgets = [
            ("Current job allowance", live.effective_capacity.capacity),
            ("Reserved for jobs", live.committed),
        ];
        let mut details = rune::col().gap(4.0);
        for (label, amount) in budgets {
            let amounts = crate::resource_settings::resource_amounts(amount);
            details = details.child(text(&format!("{label} · {amounts}")));
        }
        if live.applying() {
            let amounts =
                crate::resource_settings::resource_amounts(live.desired_capacity.capacity);
            details = details.child(text(&format!("Saved job allowance · {amounts}")));
        }
        body = body.child(details.key("settings-resources-accounting"));
    }
    let pending = if settings.saving {
        Some("Saving limits…")
    } else if saved.is_none() && !matches!(settings.preferences, Load::Failed(_)) {
        Some("Loading limits…")
    } else {
        None
    };
    if let Some(label) = pending {
        body = body.child(
            ui_components::skeleton_text_value(label, 180.0, StatusTone::Info, preferences)
                .key("settings-resources-progress"),
        );
    } else if settings.save_failed {
        body = body.child(text("Could not save. Select a limit to retry.").role("alert"));
    } else if let Load::Failed(error) = &settings.preferences {
        body = body.child(text(error).role("alert")).child(
            ActionButton::new("Retry")
                .key("settings-resources-retry")
                .finish(MetalFinish::Gunmetal)
                .on_press(State::read_resource_settings)
                .build(kit, preferences, None),
        );
    }
    body
}

fn computer_settings(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    rune::col()
        .w_full()
        .gap(16.0)
        .children(
            (state.is_local_backend() && state.connected())
                .then(|| crate::inbox_qa::settings_assistant_card(state, kit, preferences)),
        )
        .child(resource_settings(state, preferences, kit).key("settings-computer-resources"))
        .children(state.shows_workstation_pack_review().then(|| {
            ActionButton::new("Review packs")
                .key("settings-review-packs")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(State::open_workstation_pack_review_from_settings)
                .build(kit, preferences, None)
                .self_start()
        }))
}

fn backend_settings(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut body =
        rune::col()
            .key("settings-backend")
            .child(views::workstation_connection_diagnostics(
                state,
                preferences,
                kit,
            ));
    if let Some(assistant) = crate::inbox_qa::assistant_health_row(
        state,
        "settings-backend-assistant-health",
        kit,
        preferences,
    ) {
        body = body
            .child(setting_divider())
            .child(assistant.px(16.0).py(8.0));
    }
    if state.is_local_backend() {
        body = body
            .child(setting_divider())
            .child(views::workstation_runtime_diagnostics(
                state,
                preferences,
                kit,
            ));
    }
    setting_group("Backend", body, preferences, kit)
}

fn section_content(
    state: &State,
    section: SettingsSection,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    match section {
        SettingsSection::Resources => computer_settings(state, preferences, kit),
        _ => rune::col()
            .w_full()
            .gap(22.0)
            .child(setting_group(
                "About",
                setting_row(
                    PRODUCT_NAME,
                    concat!("Version ", env!("CARGO_PKG_VERSION")),
                    None,
                    kit,
                )
                .key("settings-about-app"),
                preferences,
                kit,
            ))
            .child(setting_group(
                "Workstation",
                rune::col()
                    .child(setting_row(
                        "Registration",
                        if state.registration.context.is_some() {
                            "This installation is registered with the current gateway."
                        } else {
                            "Connect and register this installation to see private activity."
                        },
                        Some(ui_components::status_pill(
                            if state.registration.context.is_some() {
                                "Registered"
                            } else {
                                "Not registered"
                            },
                            None,
                            if state.registration.context.is_some() {
                                StatusTone::Ok
                            } else {
                                StatusTone::Warn
                            },
                            kit,
                        )),
                        kit,
                    ))
                    .child(setting_divider())
                    .child(setting_row(
                        "Readiness checks",
                        "Inspect data, index, classifier, and backend readiness.",
                        Some(readiness_action(state, preferences, kit)),
                        kit,
                    )),
                preferences,
                kit,
            ))
            .child(backend_settings(state, preferences, kit)),
    }
}

/// Body for the Settings dialog, retaining the selected operational page behind it.
pub(crate) fn page(state: &State, cx: &Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let current_section = state.settings_section;
    let page_size = cx.layout_size("page-content");
    let compact = page_size.is_none_or(|size| size[0] < 580.0);
    let height = page_size
        .map(|size| (size[1] - 62.0).clamp(290.0, 580.0))
        .unwrap_or(370.0);
    let content_padding = if compact { 12.0 } else { 20.0 };

    let mut rail = rune::col()
        .key("settings-category-rail")
        .w(if compact { 124.0 } else { 168.0 })
        .h_full()
        .padding(10.0)
        .gap(4.0)
        .fill(kit.c.surface_base)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::divider());
    for section in SettingsSection::FALLBACK {
        let selected = current_section == section;
        let ink = theme::hex(if selected {
            theme::MOLTEN_ACCENT
        } else {
            theme::TEXT_SECONDARY
        });
        rail = rail.child(
            rune::row()
                .key(section.key())
                .role("button")
                .label(section.title())
                .description(if selected { "Current section" } else { "" })
                .focusable(true)
                .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
                .w_full()
                .h(34.0)
                .px(if compact { 8.0 } else { 12.0 })
                .gap(7.0)
                .center_y()
                .radius(17.0)
                .fill(if selected {
                    theme::hex(theme::MOLTEN_SELECTION)
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(if selected {
                    theme::hex(theme::MOLTEN_SELECTION)
                } else {
                    kit.c.layer_03
                })
                .child(
                    rune::icon(section.icon(), 14.0)
                        .key("icon")
                        .color(ink)
                        .a11y_hidden(),
                )
                .child(
                    rune::text(section.title())
                        .key("label")
                        .min_w(0.0)
                        .font(if selected {
                            kit.ty.ui_medium
                        } else {
                            kit.ty.small_medium
                        })
                        .color(ink)
                        .a11y_hidden(),
                )
                .on_press(move |state: &mut State| state.select_settings_section(section)),
        );
    }

    let content = rune::col()
        .key("settings-content")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(
            rune::col()
                .w_full()
                .px(content_padding)
                .pt(18.0)
                .pb(14.0)
                .gap(4.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::divider())
                .child(
                    rune::text(current_section.title())
                        .key("settings-section-title")
                        .role("heading")
                        .focusable(true)
                        .tab_index(-1)
                        .font(kit.ty.body_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY)),
                )
                .children(current_section.summary().map(|summary| {
                    rune::text(summary)
                        .font(kit.ty.small)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .wrap()
                })),
        )
        .child(
            rune::col()
                .key("settings-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    section_content(state, current_section, preferences, kit)
                        .padding(content_padding),
                ),
        );

    rune::row()
        .key("workstation-settings-body")
        .w_full()
        .h(height)
        .min_h(0.0)
        .clip_rounded(10.0)
        .child(rail)
        .child(content)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;
    use fleetworks_contracts::embedded_resources::EmbeddedResourcePreferences;
    use fleetworks_contracts::embedded_resources::ResourcePreset;
    use fleetworks_workstation::native::BackendKind;
    use rune::Env;
    use rune::Key;
    use rune::KeyEvent;
    use rune::Mods;
    use rune::Runtime;

    use crate::app;
    use crate::app::Page;
    use crate::app::State;
    use crate::local_backend::BinaryDiscoveryStatus;

    use super::SettingsSection;

    #[test]
    fn resources_are_independent_and_only_editable_for_embedded() {
        let mut state = State::fixture();
        state.fixture_show_resource_settings();
        let mut runtime = Runtime::new(
            state,
            app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        let elements = runtime.elements();
        for (key, label) in [
            ("settings-category-general", "General"),
            ("settings-category-resources", "Computer"),
        ] {
            let tab = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .expect("Settings tab");
            assert_eq!(tab.label.as_deref(), Some(label));
            assert!(tab.focusable);
            let child_rect = |child| {
                let path = format!("{}/{child}", tab.path);
                elements
                    .iter()
                    .find(|element| element.path == path)
                    .unwrap_or_else(|| panic!("missing {child} for {label}"))
                    .rect
            };
            let icon = child_rect("icon");
            let text = child_rect("label");
            assert!(icon[2] > 0.0 && text[2] > 0.0);
            assert!(icon[0] >= tab.rect[0] && icon[0] + icon[2] <= text[0]);
            assert!(text[0] + text[2] <= tab.rect[0] + tab.rect[2] + 0.5);
        }
        assert!(runtime.find("settings-category-appearance").is_none());
        assert!(runtime.find("settings-category-connection").is_none());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Changes apply when Embedded next starts."));
        let scroll = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("settings-scroll"))
            .expect("Settings scroll area")
            .rect;
        for (index, key) in [
            "settings-resource-cpu/segment1",
            "settings-resource-memory/segment2",
        ]
        .into_iter()
        .enumerate()
        {
            let (x, y) = runtime.find(key).expect("editable preset in Computer");
            assert!((scroll[0]..scroll[0] + scroll[2]).contains(&x));
            assert!((scroll[1]..scroll[1] + scroll[3]).contains(&y));
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame((2 + index) as f64 / 60.0);
        }
        assert_eq!(
            runtime.state.resource_settings.displayed(true),
            Some(EmbeddedResourcePreferences {
                cpu: ResourcePreset::Sixty,
                memory: ResourcePreset::Eighty,
                ..EmbeddedResourcePreferences::default()
            })
        );
        runtime.update(|state, _| state.backend_kind = BackendKind::Remote);
        runtime.frame(4.0 / 60.0);
        assert!(runtime.find("settings-resource-cpu").is_none());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Your operator manages Distributed limits."));
    }

    #[test]
    fn live_shrink_keeps_saved_and_effective_settings_visible() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut state = State::fixture();
            state.fixture_show_applying_resource_settings();
            let mut runtime = Runtime::new(
                state,
                app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Applying at next checkpoint"));
            assert!(tree.contains("In use 80%"));
            assert!(tree.contains("Reserved for jobs"));
        }
    }

    #[test]
    fn settings_keeps_standard_dismissal_and_system_omits_roles() {
        let mut state = crate::tests::registered_fixture();
        state.settings_open = true;
        let current_page = state.page;
        let mut runtime = Runtime::new(
            state,
            app::view,
            (1180.0, 780.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.find("settings-category-rail").is_some());
        assert!(runtime.find("settings-category-general").is_some());
        assert!(runtime.find("settings-category-connection").is_none());
        assert!(runtime.find("settings-category-resources").is_some());
        assert!(runtime.find("settings-category-models").is_none());
        assert!(runtime.find("settings-close").is_none());
        assert!(runtime.find("settings-readiness-open").is_some());
        assert!(runtime.find("settings-about-app").is_some());
        let about = runtime.accessibility_json().to_string();
        assert!(about.contains(concat!("Version ", env!("CARGO_PKG_VERSION"))));

        let (x, y) = runtime.find("close").expect("title-bar Close control");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.settings_open);
        assert_eq!(runtime.state.page, current_page);

        runtime.update(|state, _| state.open_workstation_settings());
        runtime.frame(1.0 / 60.0);
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.settings_open);

        let (x, y) = runtime
            .find("workspace-areas")
            .expect("System in navigation");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(2.0 / 60.0);
        assert!(runtime.find("nav-roles").is_some());
        let (x, y) = runtime.find("nav-tools").expect("Tools in navigation");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(2.0 / 60.0);
        assert_eq!(runtime.state.page, Page::Tools);
        assert!(!runtime.state.settings_open);
    }

    #[test]
    fn compact_settings_keeps_inference_in_computer() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Brain;
        state.backend_kind = BackendKind::Local;
        state.connection.origin = rune::TextEdit::new("local://embedded");
        state.local_backend.state_dir = Some("/fixture/embedded".into());
        state.local_backend.binary_status =
            BinaryDiscoveryStatus::Ready("/fixture/api-host".into());
        state.seed_inbox_qa_fixture(QaSettings::new(false, QaPhase::Off, 1, 1, true), None);
        state.open_workstation_settings();
        let connection_epoch = state.connection.epoch;
        let mut runtime = Runtime::new(
            state,
            app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);

        assert_eq!(runtime.state.settings_section, SettingsSection::General);
        assert!(runtime.find("settings-about-app").is_some());
        assert!(runtime.find("inbox-qa-toggle").is_none());
        let (x, y) = runtime
            .find("settings-category-resources")
            .expect("Computer in Settings");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);

        assert_eq!(runtime.state.settings_section, SettingsSection::Resources);
        assert!(runtime.find("inbox-qa-toggle").is_some());
        assert!(runtime.find("settings-computer-resources").is_some());
        for key in [
            "settings-category-connection",
            "embedded-connection-settings",
            "connect-local",
            "stop-local-backend",
            "gateway-origin",
            "local-state-dir",
            "local-binary-status",
            "setup-advanced-toggle",
        ] {
            assert!(runtime.find(key).is_none(), "{key} leaked into Settings");
        }
        let tree = runtime.accessibility_json().to_string();
        for detail in ["local://embedded", "/fixture/", "Advertised Capabilities"] {
            assert!(!tree.contains(detail), "{detail} leaked into Settings");
        }
        assert!(runtime.state.connected());
        assert_eq!(runtime.state.connection.epoch, connection_epoch);
        assert!(!runtime.state.connection_setup_active());
    }
}
