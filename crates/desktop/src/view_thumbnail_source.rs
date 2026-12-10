//! Host adapter for decoded thumbnail delivery.
use crate::{
    Browser,
    views::{thumbnail_model as view, thumbnails},
};
use fm_application::view_thumbnails as service;
use gpui::*;
use std::{collections::HashMap, rc::Rc, sync::Arc};

#[derive(Default)]
struct Installed {
    targets: HashMap<u64, WeakEntity<Browser>>,
}
impl Global for Installed {}

pub(crate) fn render_thumbnail(pixels: Arc<fm_preview::Pixels>) -> Option<Arc<RenderImage>> {
    RenderImage::from_shared_bgra(pixels.width, pixels.height, pixels).map(Arc::new)
}

fn encode(t: view::Token) -> service::Token {
    service::Token {
        owner: t.owner,
        source_epoch: t.source_epoch,
        sequence: t.sequence,
        ticket: t.scope.ticket,
        revision: t.scope.revision,
        query_generation: t.scope.query_generation,
        index: t.index,
        row: t.row,
        physical_edge: t.physical_edge,
    }
}
fn decode(t: service::Token) -> view::Token {
    view::Token {
        owner: t.owner,
        source_epoch: t.source_epoch,
        sequence: t.sequence,
        scope: view::Scope {
            ticket: t.ticket,
            revision: t.revision,
            query_generation: t.query_generation,
        },
        index: t.index,
        row: t.row,
        physical_edge: t.physical_edge,
    }
}
fn apply(event: service::Event, browser: &mut Browser, cx: &mut Context<Browser>) {
    match event {
        service::Event::FolderNonempty { token } => {
            browser.accept_view_thumbnail_nonempty(decode(token), cx);
        }
        service::Event::Manifest { token, candidates, occupancy, file_types, folder_poster } => {
            browser.accept_view_thumbnail_observed_manifest(decode(token), candidates, occupancy, file_types, folder_poster, cx);
        }
        service::Event::FolderPoster {token,pixels} => {
            browser.refresh_folder_poster(decode(token),pixels,cx);
        }
        service::Event::Image {
            token,
            candidate,
            pixels,
        } => {
            let image = pixels.and_then(render_thumbnail);
            browser.accept_view_thumbnail_image(decode(token), &candidate, image, cx);
        }
        service::Event::DiscoveryFailed { token } => {
            // A stale captured Entry cannot be repaired by retrying the same Entry.
            // The normal directory watch supplies a fresh row before the next demand.
            browser.fail_view_thumbnail_discovery(decode(token), cx);
        }
        service::Event::Invalidated { token } => {
            browser.invalidate_view_thumbnail(decode(token), cx);
        }
    }
}
pub(crate) fn install_once(browser: &mut Browser, cx: &mut Context<Browser>) {
    if !browser.is_primary {
        return;
    }
    let owner = cx.entity_id().as_u64();
    if cx
        .default_global::<Installed>()
        .targets
        .contains_key(&owner)
    {
        return;
    }
    let actor = match service::Service::shared() {
        Ok(s) => s,
        Err(e) => {
            crate::record(
                serde_json::json!({"event":"thumbnail_service_start_failed","error":e.to_string()}),
            );
            return;
        }
    };
    let receiver = match actor.receiver(owner) {
        Ok(r) => Arc::new(r),
        Err(e) => {
            crate::record(
                serde_json::json!({"event":"thumbnail_service_attach_failed","error":e.to_string()}),
            );
            return;
        }
    };
    let sink_actor = actor.clone();
    let sink: thumbnails::DemandSink = Rc::new(move |demand, cx| {
        let limits = crate::shared_preferences::entity(cx).read(cx).prefs.view.thumbnails;
        let cancel: Vec<_> = demand.cancel.into_iter().map(encode).collect();
        let start = demand
            .start
            .into_iter()
            .map(|r| service::Request {
                token: encode(r.token),
                entry: r.entry,
                cancel: r.cancel,
                limits,
            })
            .collect();
        let visible: Vec<_> = demand.prioritize.into_iter().map(encode).collect();
        for token in sink_actor.submit_prioritized(start, &cancel, &visible) {
            // Admission may evict another owner's queued lease. Settle that
            // owner's model; a closed target must never fall back to this sink.
            let target = cx
                .try_global::<Installed>()
                .and_then(|s| s.targets.get(&token.owner))
                .cloned();
            if let Some(target) = target {
                let _ = target.update(cx, |b, cx| {
                    b.fail_view_thumbnail_discovery(decode(token), cx)
                });
            }
        }
    });
    if !browser.configure_view_thumbnail_source(sink, cx) {
        actor.close_owner(owner);
        return;
    }
    let registry_target = cx.entity().downgrade();
    cx.global_mut::<Installed>()
        .targets
        .insert(owner, registry_target);
    cx.on_release(move |_, cx| {
        actor.close_owner(owner);
        if cx.has_global::<Installed>() {
            cx.global_mut::<Installed>().targets.remove(&owner);
        }
    })
    .detach();
    cx.spawn(async move |target, cx| {
        loop {
            let event = receiver.next().await;
            let Some(event) = event else {
                break;
            };
            if target.update(cx, |b, cx| apply(event, b, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Host calls this after applying the new directory/watch row versions.
/// Keep the Service reachable through its existing sink; this call does not create a new decoder.
pub(crate) fn invalidate_changed_paths(paths: &[std::path::PathBuf], cx: &mut App) {
    if paths.is_empty() || cx.try_global::<Installed>().is_none_or(|s| s.targets.is_empty()) {
        return;
    }
    let Ok(actor) = service::Service::shared() else {
        return;
    };
    for token in actor.invalidate_paths(paths) {
        let target = cx
            .try_global::<Installed>()
            .and_then(|s| s.targets.get(&token.owner))
            .cloned();
        if let Some(target) = target {
            cx.defer(move |cx| {
                let _ = target.update(cx, |b, cx| b.invalidate_view_thumbnail(decode(token), cx));
            });
        }
    }
}
