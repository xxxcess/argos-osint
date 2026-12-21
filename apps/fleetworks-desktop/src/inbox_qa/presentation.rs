//! Inline presentation for General and source-bound Inbox conversations.

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::context::Permission;
use rune::El;
use rune::Key;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use super::hint;
use super::question_link;
use super::threads;
use super::ExplainOrigin;
use super::SelectedSource;
use super::SourceOrigin;
use crate::accessibility::ViewPreferences;
use crate::icons;
use crate::inbox;
use crate::material;
use crate::ui_components::ActionButton;
use crate::State;

pub(crate) fn contextual_header(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let analysis = state.inbox_qa.source.as_ref().is_some_and(|source| {
        source.origin == SourceOrigin::Explain(ExplainOrigin::Analysis)
            || published_run(state, source).is_some()
    });
    let header = rune::row()
        .key("inbox-contextual-header")
        .w_full()
        .center_y()
        .px(14.0)
        .pt(10.0)
        .pb(4.0)
        .gap(8.0)
        .child(
            rune::icon(&icons::CHAT_THREADS, 16.0)
                .color(kit.c.icon_muted)
                .a11y_hidden(),
        )
        .child(
            rune::text("Assistant")
                .role("heading")
                .font(kit.ty.small_medium)
                .color(kit.c.std_text)
                .grow(1.0)
                .min_w(0.0),
        );
    if analysis {
        return header.child(
            ActionButton::new("Review product")
                .key(inbox::CLOSE_TOGGLE)
                .icon(&icons::CHEVRON_LEFT)
                .on_press_tx(State::close_inbox)
                .build(kit, preferences, None)
                .autofocus(),
        );
    }
    header
        .children(
            state
                .supports_inbox_threads()
                .then(|| threads::toggle_button(state, kit)),
        )
        .child(
            IconButton::new(kit.glyph.close)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .label("Close Assistant")
                .on_press_tx(State::close_inbox)
                .build(kit)
                .key(inbox::CLOSE_TOGGLE)
                .autofocus()
                .on_key(|state: &mut State, event, tx| {
                    if event.mods != rune::Mods::default() || event.key != Key::Enter {
                        return false;
                    }
                    if !tx.key_repeat() {
                        state.close_inbox(tx);
                    }
                    true
                }),
        )
}

fn published_run<'a>(
    state: &'a State,
    source: &SelectedSource,
) -> Option<(&'a AnalysisRun, Option<&'a str>)> {
    if source.reference.kind != ChatSourceKind::Job {
        return None;
    }
    if let Some(modal) = &state.analysis.product_modal {
        if let crate::app::Load::Ready(run) = &modal.run {
            if run.job_id == source.reference.id && crate::analysis::published(run) {
                return Some((run, None));
            }
        }
    }
    if let Some(snapshot) = state
        .analysis
        .exploration
        .as_ref()
        .and_then(|exploration| exploration.displayed_snapshot())
        .filter(|snapshot| {
            snapshot.run.job_id == source.reference.id && snapshot.publication.is_some()
        })
    {
        return Some((&snapshot.run, Some(&snapshot.context.source_title)));
    }
    state
        .analysis
        .run
        .as_ref()
        .filter(|run| run.job_id == source.reference.id && crate::analysis::published(run))
        .map(|run| (run, None))
}

pub(super) fn is_product(state: &State, source: &SelectedSource) -> bool {
    source.origin == SourceOrigin::Explain(ExplainOrigin::Analysis)
        || published_run(state, source).is_some()
}

pub(super) fn source_card(state: &State, kit: &Kit, preferences: ViewPreferences) -> Option<El> {
    let source = state.inbox_qa.source.as_ref()?;
    if state.inbox_threads_open() || !state.can_ask_about_inbox_source(&source.reference) {
        return None;
    }
    let product = published_run(state, source);
    let kind = if is_product(state, source) {
        "Published product"
    } else if source.reference.kind == ChatSourceKind::Job {
        "Attached job"
    } else {
        "Attached readiness check"
    };
    let revision = product.map(|(run, _)| format!("Revision {}", run.scope.revision));
    let title = if source.origin == SourceOrigin::Explain(ExplainOrigin::Analysis)
        && !source.title.trim().is_empty()
    {
        source.title.as_str()
    } else {
        product
            .map(|(run, _)| run.lens.label())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                if source.title.trim().is_empty() {
                    kind
                } else {
                    &source.title
                }
            })
    };
    let dataset = product
        .and_then(|(run, dataset)| {
            dataset
                .map(str::to_owned)
                .or_else(|| state.analysis_source_title(run))
        })
        .filter(|dataset| {
            title != dataset
                && !title
                    .strip_prefix(dataset)
                    .is_some_and(|suffix| suffix.starts_with(" · "))
        });
    Some(
        rune::col()
            .w_full()
            .px(14.0)
            .pt(6.0)
            .pb(6.0)
            .child(material::glass_panel(
                rune::col()
                    .key("inbox-qa-source-context")
                    .role("group")
                    .label(format!("{kind}, {title}"))
                    .w_full()
                    .min_w(0.0)
                    .padding(11.0)
                    .gap(4.0)
                    .radius(9.0)
                    .child(
                        rune::text(kind)
                            .font(kit.ty.text_xsmall_medium)
                            .color(kit.c.text_accent)
                            .wrap_anywhere(),
                    )
                    .child(
                        rune::text(title)
                            .font(kit.ty.small_medium)
                            .color(kit.c.std_text)
                            .w_full()
                            .wrap_anywhere(),
                    )
                    .children(dataset.as_deref().map(|dataset| hint(dataset, kit)))
                    .children(revision.as_deref().map(|revision| hint(revision, kit))),
                preferences,
            )),
    )
}

pub(super) fn first_question(
    state: &State,
    source: &SelectedSource,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let product = is_product(state, source);
    let (description, questions): (&str, &[&str]) = if product {
        (
            "Ask about this product or choose a question.",
            &[
                "What did this analysis find?",
                "What evidence supports this product?",
            ],
        )
    } else if source.reference.kind == ChatSourceKind::Job {
        (
            "Ask about this job or choose a question.",
            &[
                "What is the current status of this job?",
                "What happened with this job?",
            ],
        )
    } else {
        (
            "Ask about this readiness check.",
            &["Is this readiness check ready now?"],
        )
    };
    let mut view = rune::col()
        .key("inbox-qa-first-question")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(hint("New conversation", kit));
    if state.permission(Permission::SubmitInteractive) {
        view = view.child(
            rune::text(description)
                .font(kit.ty.small)
                .color(kit.c.std_text)
                .wrap(),
        );
        view = view.children(questions.iter().enumerate().map(|(index, &question)| {
            question_link(
                format!("inbox-qa-source-starter-{index}"),
                question,
                state.can_send_inbox_qa(),
                move |state, tx| state.send_scoped_starter(question, tx),
                kit,
                preferences,
            )
        }));
    }
    view
}
