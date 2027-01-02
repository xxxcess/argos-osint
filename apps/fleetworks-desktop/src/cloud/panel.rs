//! Both Venture routes share the same avatar, selection and clock.
mod decisions;
mod live;
mod messages;

use rune::Color;
use rune::El;
use rune::Key;
use rune::ScrollSpec;
use rune::Tx;
use rune_kit::Kit;

use super::{galaxy, Event, Pick, Signal, Source};
use crate::accessibility::ViewPreferences;
use crate::material;
use crate::theme;
use crate::State;

fn action(
    key: impl Into<String>,
    label: impl Into<String>,
    kit: &Kit,
    activate: impl Fn(&mut State, &mut Tx) + Copy + 'static,
) -> El {
    let label = label.into();
    rune::row()
        .key(key.into())
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .focus_ring(1.5, 1., kit.c.border_focus)
        .hover(kit.c.layer_03)
        .press(kit.c.layer_03)
        .radius(7.)
        .center_y()
        .on_press_tx(activate)
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                activate(state, tx);
            }
            true
        })
}

fn chip(
    key: &str,
    label: &str,
    selected: bool,
    color: Color,
    kit: &Kit,
    activate: impl Fn(&mut State, &mut Tx) + Copy + 'static,
) -> El {
    action(key, label, kit, activate)
        .h(26.)
        .px(7.)
        .center()
        .fill(color.alpha(if selected { 0.18 } else { 0.045 }))
        .border(1., color.alpha(if selected { 0.68 } else { 0.14 }))
        .child(
            rune::text(label.to_owned())
                .font(kit.ty.small_medium)
                .color(color),
        )
}

// Keep the same primitive order in the narrow rail and the expanded trace.
// Signal colors on traveling pulses are keyed separately by the trace filters.
fn primitive_key(kit: &Kit, compact: bool) -> El {
    let (key, view) = if compact {
        ("activity-key", rune::col().gap(1.))
    } else {
        ("activity-roles", rune::row().gap(10.).center_y().scroll_x())
    };
    let mut view = view.key(key).role("group").label("Activity color key");
    for (name, color) in galaxy::formation::ARMS {
        let label = if compact {
            match name {
                "Perception" => "Perc",
                "Memory" => "Mem",
                "Association" => "Link",
                "Prediction" => "Pred",
                "Attention" => "Attn",
                _ => name,
            }
        } else {
            name
        };
        view = view.child(
            rune::row()
                .center_y()
                .gap(4.)
                .label(name)
                .help(name)
                .child(rune::el().size(6., 6.).radius(3.).fill(theme::hex(color)))
                .child(
                    rune::text(label)
                        .font(rune::TextStyle {
                            size: if compact { 10. } else { 12. },
                            line_height: if compact { 12. } else { 16. },
                            ..kit.ty.small_medium
                        })
                        .color(kit.c.text_base),
                ),
        );
    }
    view
}

pub(crate) fn avatar(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    state.cloud.reduced.set(preferences.reduced_motion);
    let open = state.cloud.open;
    let verb = if open { "Close" } else { "Open" };
    let mut label = format!("Activity · {verb} active trace");
    for source in Source::ALL {
        if let Some(event) = state
            .cloud
            .events
            .iter()
            .rev()
            .find(|event| event.source == source && state.clock - event.at < super::RECENT)
        {
            label.push_str(&format!(" · {} · {}", source.label(), event.label));
        }
    }
    let monitoring = state.vigil_monitoring();
    if monitoring {
        label.push_str(" · Vigil monitoring");
    }
    let mut control = action("venture-cloud", label, kit, |state, tx| {
        if state.cloud.open {
            state.close_cloud(tx);
        } else {
            state.workstation_menu = None;
            state.host_pulse_open = false;
            if state.inbox.open
                && !state.general_assistant_inline()
                && !state.has_active_confirmation()
                && !state.settings_modal_open()
            {
                state.close_inbox(tx);
            }
            state.cloud.open = true;
            tx.focus("cloud-close", tx.by_keys());
        }
    })
    .expanded(open)
    .size(44., 44.)
    .center()
    .child(galaxy::activity(state))
    .children(monitoring.then(|| {
        rune::el()
            .key("activity-vigil")
            .absolute(35., 2.)
            .size(7., 7.)
            .radius(3.5)
            .fill(theme::hex("#54efaf"))
            .inert()
            .a11y_hidden()
    }));
    if open {
        control = control.fill(theme::hex("#193342"));
    }
    crate::app::venture_action_caption(control, "Activity", kit).child(primitive_key(kit, true))
}

fn select(state: &mut State, e: Event, tx: &mut Tx) {
    state.cloud.narrative.active = None;
    state.cloud.selected = Some(e);
    state.cloud.reveal_link(tx);
}

// Keep both directions of trace navigation without mounting a second cloud.
// A role or hop is scoped to the event's source, even when names overlap.
fn route_controls(event: Event, kit: &Kit) -> El {
    let mut row = rune::row().center_y().gap(3.).min_w(0.).grow(1.).scroll_x();
    let arms = galaxy::formation::ARMS;
    let control = |key: String, label: &str, pick: Pick, color| {
        chip(&key, label, false, color, kit, move |state, tx| {
            state.cloud.reset_selection();
            state.cloud.picked = Some(pick);
            state.cloud.reveal_link(tx);
            tx.scroll_to("cloud-list", 0., 0.);
            tx.focus("cloud-live", tx.by_keys());
        })
    };
    for (i, node) in event.route.into_iter().enumerate() {
        let (name, hue) = arms[node % arms.len()];
        if i > 0 {
            let prev = event.route[i - 1];
            let from = arms[prev % arms.len()].0;
            let label = format!(
                "Show {} events linking {from} and {name}",
                event.source.label()
            );
            row = row.child(
                control(
                    format!("cloud-hop-{i}"),
                    "→",
                    Pick::Edge(prev, node),
                    kit.c.text_muted,
                )
                .label(label.clone())
                .help(label),
            );
        }
        let label = format!("Show {} events using {name}", event.source.label());
        row = row.child(
            control(
                format!("cloud-role-{i}"),
                name,
                Pick::Node(node),
                theme::hex(hue),
            )
            .label(label.clone())
            .help(label),
        );
    }
    row
}

fn event_row(e: Event, selected: bool, kit: &Kit, compact: bool) -> El {
    let color = e.signal.color();
    let tag = e.signal.info().0;
    let name = e.source.label();
    let detail = format!(
        "{} · {} · {} · {} units · {}",
        name,
        tag,
        e.label,
        e.units,
        galaxy::route_label(e)
    );
    let seconds = e.at.max(0.) as u64;
    let mut row = action(
        format!("cloud-event-{}", e.id),
        detail,
        kit,
        move |state, tx| select(state, e, tx),
    )
    .px(7.)
    .gap(7.)
    .h(32.)
    .w_full()
    .fill(color.alpha(if selected { 0.16 } else { 0.025 }))
    .border(1., color.alpha(if selected { 0.55 } else { 0.04 }))
    .child(
        rune::text(format!("{:02}:{:02}", seconds / 60, seconds % 60))
            .font(kit.ty.small)
            .color(kit.c.text_muted),
    )
    .child(
        rune::text(name)
            .font(kit.ty.small_medium)
            .w(85.)
            .color(kit.c.text_base),
    )
    .child(
        rune::text(tag)
            .font(kit.ty.small_medium)
            .w(57.)
            .color(color),
    );
    if !compact && e.units > 1 {
        row = row
            .child(
                rune::text(e.label)
                    .font(kit.ty.text_xsmall)
                    .color(kit.c.text_base)
                    .min_w(0.)
                    .grow(1.)
                    .single_line(),
            )
            .child(
                rune::text(format!("×{}", e.units))
                    .font(kit.ty.small)
                    .color(color),
            );
    } else {
        row = row.child(
            rune::text(e.label)
                .font(kit.ty.small)
                .min_w(0.)
                .grow(1.)
                .color(kit.c.text_base)
                .single_line(),
        );
    }
    row
}

fn processes(state: &State, kit: &Kit, compact: bool) -> El {
    let cloud = &state.cloud;
    let mut list = rune::col()
        .key("cloud-process-list")
        .gap(3.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for source in Source::ALL {
        let expanded = cloud.expanded == Some(source);
        let mut events = cloud
            .events
            .iter()
            .rev()
            .filter(|e| e.source == source)
            .peekable();
        let signal = events.peek().map(|e| e.signal);
        let color = signal.map_or(kit.c.text_muted, Signal::color);
        let name = source.label();
        let row = action(
            format!("cloud-source-{source:?}"),
            name,
            kit,
            move |state, _| {
                state.cloud.expanded = (!expanded).then_some(source);
            },
        )
        .h(36.)
        .px(8.)
        .gap(7.)
        .expanded(expanded)
        .child(rune::el().size(6., 6.).radius(3.).fill(color))
        .child(
            rune::text(name)
                .font(kit.ty.text_xsmall_medium)
                .color(kit.c.text_base)
                .grow(1.),
        )
        .child(
            rune::text(signal.map_or("—", |s| s.info().0))
                .font(kit.ty.small)
                .color(color),
        )
        .child(
            rune::text(if expanded { "−" } else { "+" })
                .font(kit.ty.ui)
                .color(kit.c.text_muted),
        );
        list = list.child(row);
        if expanded {
            if signal.is_none() {
                list = list.child(crate::views::quiet("No activity observed", kit));
            }
            for e in events.copied() {
                let op = action(
                    format!("cloud-operation-{}", e.id),
                    e.label,
                    kit,
                    move |state, tx| {
                        state.cloud.reset_selection();
                        select(state, e, tx);
                        if compact {
                            state.cloud.processes = false;
                            tx.focus(format!("cloud-event-{}", e.id), tx.by_keys());
                        }
                        tx.scroll_into_view(format!("cloud-event-{}", e.id));
                    },
                )
                .h(26.)
                .px(12.)
                .gap(6.)
                .child(rune::el().size(4., 4.).radius(2.).fill(e.signal.color()))
                .child(
                    rune::text(e.label)
                        .font(kit.ty.small)
                        .color(
                            if cloud.selected.is_some_and(|s| s.id == e.id)
                                || cloud.narrative.active.is_some_and(|m| m.includes(e))
                            {
                                e.signal.color()
                            } else {
                                kit.c.text_base
                            },
                        )
                        .single_line(),
                );
                list = list.child(op);
            }
        }
    }
    list
}

pub(crate) fn overlay(
    state: &State,
    cx: &rune::Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    layers: &mut Vec<El>,
) {
    let cloud = &state.cloud;
    if !cloud.open
        || state.has_active_confirmation()
        || state.settings_modal_open()
        || state.venture_search_blocked()
    {
        return;
    }
    let [width, height] = cx.layout_size("native-canvas").unwrap_or([640., 480.]);
    let dock = if state.venture.open {
        0.
    } else {
        state
            .inbox_dock_width()
            .filter(|_| !state.has_active_confirmation() && !state.general_assistant_inline())
            .unwrap_or(0.)
    };
    let w = (width - crate::app::CONTEXT_RAIL_WIDTH - dock - 12.).max(310.);
    let available = (height - 64.).max(220.);
    if cloud.live.waiting || cloud.decision.is_some() {
        let still = preferences.reduced_motion || cloud.still;
        let replay =
            if let Some(playback) = cloud.decision.as_ref().filter(|p| p.receipt.is_none()) {
                decisions::view(playback, kit, w, available, still)
            } else {
                live::view(cloud, kit, w, available, still)
            }
            .absolute(6., (height - available - 6.).max(0.));
        layers.push(
            material::glass(replay, material::GlassSurface::Overlay, preferences)
                .backdrop_blur(0.)
                .fill(theme::hex("#101a29")),
        );
        return;
    }
    let deck = messages::height(cloud, available);
    let wrap_filters = w < 750.;
    let reserve = if deck > 0. { deck + 8. } else { 0. } + if wrap_filters { 34. } else { 0. };
    let h = if cloud.enlarged {
        available
    } else {
        ((height * 0.39).clamp(220., 334.) + reserve + 26.).min(available)
    };
    let color = kit.c.text_base;
    let compact = w < 945.;
    let mut filters = rune::row()
        .key("cloud-filters")
        .gap(4.)
        .center_y()
        .grow(1.)
        .min_w(0.)
        .scroll_x()
        .child(chip(
            "cloud-all",
            "All",
            cloud.filter.is_none() && cloud.picked.is_none() && cloud.narrative.active.is_none(),
            color,
            kit,
            |state, tx| {
                state.cloud.reset_selection();
                tx.scroll_to("cloud-list", 0., 0.);
            },
        ));
    for signal in Signal::ALL {
        let label = signal.info().0;
        filters = filters.child(chip(
            &format!("cloud-filter-{label}"),
            label,
            cloud.filter == Some(signal),
            signal.color(),
            kit,
            move |state, tx| {
                let clear = state.cloud.filter == Some(signal);
                state.cloud.reset_selection();
                state.cloud.filter = (!clear).then_some(signal);
                tx.scroll_to("cloud-list", 0., 0.);
            },
        ));
    }
    let mut controls = rune::row().gap(5.).center_y().child(
        rune::text("Active trace")
            .font(kit.ty.ui_medium)
            .color(color),
    );
    let extra_filters = if wrap_filters {
        controls = controls.scroll_x().child(rune::el().grow(1.));
        Some(rune::row().h(26.).center_y().child(filters))
    } else {
        controls = controls.child(filters);
        None
    };
    controls = controls
        .child(
            chip(
                "cloud-live-decisions",
                "Live decisions",
                false,
                theme::hex("#54efaf"),
                kit,
                State::open_live_decisions,
            )
            .help("Follow measured choices in this workspace"),
        )
        .child(
            chip(
                "cloud-decisions",
                "Decision replay",
                false,
                theme::hex("#80dce8"),
                kit,
                |state, tx| state.start_decision(0, tx),
            )
            .help("Explore recorded model decisions on simulated inputs"),
        )
        .child(
            chip(
                "cloud-reset-view",
                "Reset view",
                false,
                color,
                kit,
                |state, tx| {
                    state.cloud.reset_visualization(state.clock);
                    if state.scoped_logs.window_focused
                        && !state.cloud.still
                        && !state.cloud.reduced.get()
                    {
                        tx.wake_at(state.clock);
                    }
                    tx.scroll_to("cloud-list", 0., 0.);
                },
            )
            .help("Reset trace filters, selection, and view without clearing history"),
        );
    if !preferences.reduced_motion {
        controls = controls.child(
            chip(
                "cloud-motion",
                if cloud.still { "Animate" } else { "Still" },
                cloud.still,
                color,
                kit,
                State::toggle_cloud_motion,
            )
            .help("Toggle motion without stopping activity collection"),
        );
    }
    controls = controls
        .child(
            chip(
                "cloud-size",
                if cloud.enlarged { "Shrink" } else { "Enlarge" },
                cloud.enlarged,
                color,
                kit,
                |state, _| state.cloud.enlarged = !state.cloud.enlarged,
            )
            .expanded(cloud.enlarged),
        )
        .child(
            chip(
                "cloud-processes",
                "Processes",
                cloud.processes,
                color,
                kit,
                |state, _| {
                    state.cloud.processes = !state.cloud.processes;
                },
            )
            .expanded(cloud.processes),
        )
        .child(chip(
            "cloud-close",
            "Close",
            false,
            color,
            kit,
            State::close_cloud,
        ));
    let mut events = rune::col()
        .key("cloud-list")
        .grow(1.)
        .min_h(0.)
        .gap(2.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let mut count = 0;
    for e in cloud.events.iter().rev().copied().filter(|e| {
        cloud.filter.is_none_or(|s| e.signal == s)
            && cloud.picked.is_none_or(|p| p.matches(*e))
            && cloud.narrative.active.is_none_or(|m| m.includes(*e))
    }) {
        count += 1;
        events = events.child(event_row(
            e,
            cloud.narrative.active.is_some() || cloud.selected.is_some_and(|s| s.id == e.id),
            kit,
            compact,
        ));
    }
    if count == 0 {
        events=events.child(crate::views::quiet(if cloud.events.is_empty() {
            "No activity yet. Studio, Vigil, BBK and authorized jobs appear here as they report work."
        }else{"No matching events. Choose All to see the full trace."},kit));
    }
    let status = if let Some(message) = cloud.narrative.active {
        let noun = if count == 1 { "event" } else { "events" };
        format!("{} · {count} linked {noun}", message.last.source.label())
    } else if cloud.picked.is_some() {
        format!("Shared path · {count} events")
    } else {
        format!(
            "{} events · Session time{}{}",
            count,
            if state.vigil_monitoring() {
                " · Vigil monitoring"
            } else {
                ""
            },
            if cloud.summarized > 0 {
                " · Motion condensed"
            } else {
                ""
            }
        )
    };
    let mut footer = rune::row().center_y().gap(6.).h(28.);
    footer = footer.child(if let Some(event) = cloud.selected {
        route_controls(event, kit)
    } else {
        rune::text(status.clone())
            .truncate()
            .help_when_truncated(status)
            .min_w(0.)
            .grow(1.)
            .font(kit.ty.small)
            .color(kit.c.text_muted)
    });
    if cloud.selected.is_some()
        || cloud.picked.is_some()
        || cloud.filter.is_some()
        || cloud.narrative.active.is_some()
    {
        footer = footer.child(chip(
            "cloud-live",
            "Back to live",
            false,
            theme::hex("#69dfc4"),
            kit,
            |state, tx| {
                state.cloud.reset_selection();
                tx.scroll_to("cloud-list", 0., 0.);
            },
        ));
    }
    let mut body = rune::row().gap(10.).min_h(0.).grow(1.);
    if !compact || !cloud.processes {
        body = body.child(
            rune::col()
                .w(0.)
                .min_w(0.)
                .grow(1.)
                .child(events)
                .child(footer),
        );
    }
    if cloud.processes {
        let list = processes(state, kit, compact);
        body = body.child(if compact { list.grow(1.) } else { list.w(236.) });
    }
    let mut panel = rune::col()
        .key("active-trace")
        .role("group")
        .label("Active trace")
        .absolute(6., (height - h - 6.).max(0.))
        .size(w, h)
        .radius(16.)
        .padding(12.)
        .gap(8.)
        .focus_return("venture-cloud")
        .transition(crate::app::surface_transition(
            preferences.reduced_motion || cloud.still,
            rune::Transition::offset(-22., 0.),
        ))
        .child(controls);
    if let Some(row) = extra_filters {
        panel = panel.child(row);
    }
    panel = panel.child(primitive_key(kit, false)).child(body);
    if deck > 0. {
        panel = panel.child(messages::deck(cloud, deck, compact, kit));
    }
    layers.push(
        material::glass(panel, material::GlassSurface::Overlay, preferences)
            .backdrop_blur(0.)
            .fill(theme::hex("#101a29")),
    );
}
