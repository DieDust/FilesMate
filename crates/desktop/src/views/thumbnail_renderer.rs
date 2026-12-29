//! Real decoded images over the existing folder silhouette; no decoder or animation.
use super::thumbnail_picture::Picture;
use super::{
    folder_cover,
    thumbnail_model::{Slot, Snapshot},
};
use crate::{ui_icons, ui_style};
#[cfg(feature = "c-folder-cover-v4")]
use fm_application::view_thumbnails::FolderOccupancy;
use fm_contracts::{DirectoryRow, ThemeSnapshot};
use fm_settings::view_preferences::ThumbnailFit;
use gpui::{prelude::*, *};

/// Delay the snapshot until after the viewport lease reconciliation and atlas eviction.
/// Measurement creates only fixed geometry; it cannot discover, decode or pin an old image.
pub struct ThumbnailIcon {
    owner: u64,
    scope: Option<super::thumbnail_model::Scope>,
    index: usize,
    row: DirectoryRow,
    edge: f32,
    theme: ThemeSnapshot,
    fit: ThumbnailFit,
}
impl ThumbnailIcon {
    pub fn new(
        owner: u64,
        scope: Option<super::thumbnail_model::Scope>,
        index: usize,
        row: DirectoryRow,
        edge: f32,
        theme: ThemeSnapshot,
        fit: ThumbnailFit,
    ) -> Self {
        Self {
            owner,
            scope,
            index,
            row,
            edge,
            theme,
            fit,
        }
    }
}
impl IntoElement for ThumbnailIcon {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for ThumbnailIcon {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size = size(px(self.edge).into(), px(self.edge).into());
        style.flex_shrink = 0.;
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if self.row.available && let Some(original)=ui_icons::system::embedded_entry_icon(&self.row.entry, self.edge, Some(self.owner)) {
            let mut inner=ui_icons::system::visible_icon(original, self.edge).into_any_element();
            inner.prepaint_as_root(bounds.origin,bounds.size.map(AvailableSpace::Definite),w,cx);
            return inner;
        }
        let snapshot = super::thumbnails::snapshot(
            self.owner,
            self.scope,
            self.index,
            &self.row,
            self.edge,
            w.scale_factor(),
            self.fit,
            cx,
        );
        // No directory IO or decoding here. A bound snapshot is the only
        // R8 source of occupancy; placeholder/gallery paint cannot infer it.
        #[cfg(feature = "c-folder-cover-v4")]
        let direct_folder_fact = self.row.entry.is_dir
            && snapshot.as_ref().is_some_and(|s| s.occupancy != FolderOccupancy::Unknown);
        #[cfg(not(feature = "c-folder-cover-v4"))]
        let direct_folder_fact = false;
        let mut inner = icon(
            &self.row.entry.name,
            self.row.entry.is_dir,
            self.edge,
            Some(self.owner),
            &self.theme,
            snapshot,
            super::thumbnails::candidate(self.owner, cx),
            self.fit,
            cfg!(feature = "c-folder-cover-v4") && (self.scope.is_some() || direct_folder_fact) && self.row.available && !self.row.entry.is_link,
            w,
        )
        .into_any_element();
        inner.prepaint_as_root(
            bounds.origin,
            bounds.size.map(AvailableSpace::Definite),
            w,
            cx,
        );
        inner
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        inner: &mut AnyElement,
        w: &mut Window,
        cx: &mut App,
    ) {
        inner.paint(w, cx);
    }
}

fn icon(
    name: &str,
    is_dir: bool,
    edge: f32,
    viewport: Option<u64>,
    theme: &ThemeSnapshot,
    snapshot: Option<Snapshot<Picture>>,
    candidate: folder_cover::Candidate,
    fit: ThumbnailFit,
    cover_eligible: bool,
    window: &mut Window,
) -> Div {
    // Keep actual photo covers, but do not replace empty folders or placeholders
    // with FilesMate's cover artwork when the user chose Windows icons.
    if is_dir && ui_icons::locations::enabled(theme)
        && !snapshot.as_ref().is_some_and(|s| s.slots.iter().take(s.reserved)
            .any(|slot| matches!(slot, Slot::Ready { .. })))
    {
        return div().size(px(edge)).flex_none()
            .child(ui_icons::file_icon_with_viewport(name, true, edge, viewport));
    }
    #[cfg(feature = "c-folder-cover-v4")]
    if cover_eligible && is_dir && (16.0..=256.0).contains(&edge)
        && candidate == folder_cover::Candidate::Partition
    {
        let occupancy = snapshot.as_ref().map_or(FolderOccupancy::Unknown, |s| s.occupancy);
        if edge >= 48.0 || occupancy != FolderOccupancy::Unknown {
            return c_folder_icon(edge, occupancy, snapshot.as_ref(), window);
        }
    }

    #[cfg(not(feature = "c-folder-cover-v4"))]
    let _ = cover_eligible;
    let metrics = ui_style::Metrics::new(theme);
    let base = || ui_icons::file_icon_with_viewport(name, is_dir, edge, viewport);
    let mut body = div().relative().size(px(edge)).flex_shrink_0();
    let Some(snapshot) = snapshot else {
        return body.child(base());
    };
    if !is_dir {
        return match &snapshot.slots[0] {
            // Contain keeps the complete source (including alpha) visible. The
            // tile owns selection/focus; a square photo frame falsely suggests
            // the image itself is square and clips its corners.
            Slot::Ready { image, .. } if fit == ThumbnailFit::Contain => {
                body = body.child(img(image.raw.clone()).absolute().left_0().top_0()
                    .size(px(edge)).flex_none().object_fit(ObjectFit::Contain));
                // CAD sheets often have wide white margins. Keep the type visible
                // at list sizes without obscuring the drawing in a square crop.
                if edge < 32. {
                    use fm_platform_windows::thumbnail_preview::{CadKind, cad_kind};
                    if let Some(kind) = name.rsplit_once('.').and_then(|(_, ext)| cad_kind(ext)) {
                        let tint = match kind {
                            CadKind::Part => 0xd54632,
                            CadKind::Assembly => 0x10846c,
                            CadKind::Drawing => 0x2466cb,
                        };
                        body = body.child(div().absolute().left(px(edge * 0.15)).bottom_0()
                            .w(px(edge * 0.7)).h(px(2.)).rounded(px(1.)).bg(rgb(tint)));
                    }
                }
                body
            }
            Slot::Ready { image, .. } => body
                .flex()
                .rounded(px(metrics.control_radius.min(edge * 0.15)))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(ui_style::role_surface(
                    theme,
                    ui_style::SurfaceRole::Floating,
                ))
                .child(
                    img(image.raw.clone())
                        .size_full()
                        .rounded(px(metrics.control_radius.min(edge * 0.15)))
                        .object_fit(match fit {
                            ThumbnailFit::Contain => ObjectFit::Contain,
                            ThumbnailFit::Cover => ObjectFit::Cover,
                        }),
                ),
            _ => body.child(base()),
        };
    }
    body = body.child(base());
    if snapshot
        .slots
        .iter()
        .take(snapshot.reserved)
        .all(|s| matches!(s, Slot::Failed))
    {
        return body;
    }

    if candidate == folder_cover::Candidate::Partition {
        use crate::settings_tab::folder_presenter::FolderThumbnailPresenter as Presenter;
        let count = snapshot.reserved.min(3);
        let photos = snapshot.slots.iter().take(count).enumerate().map(|(index, slot)| {
            match slot {
                Slot::Ready { image, .. } => img(image.folder_photo(
                    Presenter::spec(edge,count,index,theme,window.scale_factor()),window))
                    .size_full().object_fit(ObjectFit::Contain).into_any_element(),
                Slot::Pending => div().size_full().into_any_element(),
                Slot::Failed => div().size_full().into_any_element(),
            }
        }).collect();
        return Presenter::render(edge, theme, photos);
    }

    let slots = folder_cover::variant(candidate, edge, snapshot.reserved);
    for index in folder_cover::paint_order(candidate, snapshot.reserved) {
        let Some(slot) = slots[index] else {
            continue;
        };
        let radius = metrics
            .control_radius
            .min(slot.width * 0.18)
            .min(slot.height * 0.18);
        let frame = div()
            .absolute()
            .left(px(slot.x))
            .top(px(slot.y))
            .w(px(slot.width))
            .h(px(slot.height))
            .rounded(px(radius))
            .overflow_hidden();
        body = body.child(match &snapshot.slots[index] {
            Slot::Ready { image, .. } => {
                let single = snapshot.reserved == 1;
                let bitmap = if single {
                    image.raw.clone()
                } else {
                    image.cover(
                        (slot.width - 2.).max(1.) / (slot.height - 2.).max(1.),
                        window,
                    )
                };
                frame
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(ui_style::role_surface(
                        theme,
                        ui_style::SurfaceRole::Floating,
                    ))
                    .child(
                        img(bitmap)
                            .size_full()
                            .rounded(px(radius))
                            .object_fit(if single {
                                ObjectFit::Contain
                            } else {
                                ObjectFit::Cover
                            }),
                    )
            }
            Slot::Pending => {
                frame
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(ui_style::role_surface(
                        theme,
                        ui_style::SurfaceRole::QuickResult,
                    ))
            }
            Slot::Failed => frame,
        });
    }
    body
}

#[cfg(feature = "c-folder-cover-v4")]
pub(crate) fn cover_file_inserts(types: &fm_application::view_thumbnails::FolderFileTypes,
    failed: usize, available: usize) -> Vec<(bool, &str)> {
    let mut folder_inserted = false;
    let mut result = types.entries().filter(|(directory, _)| {
        if !directory { return true; }
        !std::mem::replace(&mut folder_inserted, true)
    }).take(available).collect::<Vec<_>>();
    if failed > 0 && result.len() < available && !result.iter().any(|&(directory, suffix)|
        !directory && fm_preview::thumbnails::bundled_file_kind(suffix) == "generic")
    {
        result.push((false, ""));
    }
    result
}

/// Presentation only. Disabling folder contents must not infer directory occupancy or start discovery.
pub(crate) fn folder_when_contents_hidden(entry: &fm_contracts::Entry, available: bool,
    show_contents: bool, edge: f32) -> Option<AnyElement> {
    #[cfg(feature = "c-folder-cover-v4")]
    if !show_contents && available && entry.is_dir && !entry.is_link && !ui_icons::system::enabled() {
        return Some(ClosedFolderFace {edge}.into_any_element());
    }
    None
}

#[cfg(feature = "c-folder-cover-v4")]
#[derive(IntoElement)]
struct ClosedFolderFace { edge: f32 }

#[cfg(feature = "c-folder-cover-v4")]
impl RenderOnce for ClosedFolderFace {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        // Select exactly the same two static layers, at the actual window scale, as a verified empty folder.
        c_folder_icon(self.edge, FolderOccupancy::Empty, None, window)
    }
}

#[cfg(feature = "c-folder-cover-v4")]
fn c_folder_icon(
    edge: f32,
    occupancy: FolderOccupancy,
    snapshot: Option<&Snapshot<Picture>>,
    window: &mut Window,
) -> Div {
    use super::c_folder_cover::Plan;

    let tile = || div().relative().size(px(edge)).flex_shrink_0().overflow_hidden();
    let scale = window.scale_factor();
    let face = |layer: &'static str, fallback: &'static str| {
        let name = ui_icons::cover_c_quality_assets::resource(layer, edge, scale)
            .unwrap_or_else(|| fallback.to_owned());
        img(name).absolute().left_0().top_0().size(px(edge)).object_fit(ObjectFit::Fill)
    };
    // Separate shell occupancy from any media projection. Unknown retains
    // the prior neutral icon; absence/failure of thumbnails is not evidence
    // of a physically empty folder. Proven-empty also blocks stale images.
    let neutral = || tile().child(ui_icons::bundled_file_icon("",true,edge));
    let open_shell = || tile().child(face("deep-rear","filesmate/cover-c-deep-rear.svg"));
    let front = || face("front","filesmate/cover-c-front.svg");
    let child_folder = |side: f32| {
        let name = ui_icons::cover_c_quality_assets::resource("child", side, scale)
            .unwrap_or_else(|| "filesmate/cover-c-child-folder.svg".to_owned());
        img(name).size(px(side))
    };
    if occupancy == FolderOccupancy::Empty {
        return open_shell().child(face("closed","filesmate/cover-c-closed.svg"));
    }
    if occupancy == FolderOccupancy::Unknown { return neutral(); }
    let Some(snapshot) = snapshot else { return open_shell().child(front()); };
    if snapshot.slots.iter().take(snapshot.reserved).any(|x| matches!(x, Slot::Pending)) {
        return open_shell().child(front());
    }
    let mut photos: Vec<&Picture> = snapshot.slots.iter()
        .take(snapshot.reserved).filter_map(|slot| match slot {
            Slot::Ready { image, .. } => Some(image),
            _ => None,
        }).collect();
    let mut unusable = snapshot.failed_media;
    loop {
        let count = photos.len();
        let inserts = cover_file_inserts(&snapshot.file_types, unusable, 3-count);
        if count + inserts.len() == 0 { return open_shell().child(front()); }
        if count == 0 && inserts.len() == 1 && inserts[0].0 {
            // Enlarge the same insert used for mixed contents, keeping its
            // lower edge inside the shared pocket.
            let unit = edge / 64.;
            return open_shell()
                .child(child_folder(46. * unit).absolute().left(px(11. * unit)).top(px(9. * unit)))
                .child(front());
        }
        if edge < 48. {
            return open_shell().child(front());
        }
        let mut sizes: Vec<_> = photos.iter().map(|photo| {
            let size = photo.raw.size(0);
            (size.width.0 as u32, size.height.0 as u32)
        }).collect();
        sizes.extend(std::iter::repeat_n((128,128),inserts.len()));
        let Some(plan)=Plan::new(edge,scale,&sizes) else {return open_shell().child(front())};
        let mut safe=Vec::with_capacity(count);
        let mut rendered=Vec::with_capacity(count);
        for (i,picture) in photos.iter().copied().enumerate(){
            let (w,h)=sizes[i];
            let Some(spec)=plan.spec(i) else {continue};
            let texture=spec.texture_spec(w,h);
            let raw=texture.is_none();
            let image=if raw{
                picture.raw.as_bytes(0).filter(|bytes|bytes.len()==(w*h*4) as usize
                    && bytes.chunks_exact(4).any(|p|p[3]>0)).map(|_|picture.raw.clone())
            }else{texture.and_then(|t|picture.folder_cover_v4(t,window))};
            if let Some(image)=image {
                let bounds=if raw{spec.raw_bounds(w,h)}else{spec.rect()};
                safe.push(picture);rendered.push((bounds,image,raw));
            }
        }
        if safe.len()!=count {
            unusable+=count-safe.len();
            photos=safe;
            continue;
        }
        let k=edge/plan.physical();
        let place=|r:super::c_folder_cover::Rect| div().absolute()
            .left(px(f32::from(r.x)*k)).top(px(f32::from(r.y)*k))
            .w(px(f32::from(r.w)*k)).h(px(f32::from(r.h)*k));
        let mut body=open_shell();
        for (cell,image,raw) in rendered {
            if raw {
                // Native textures can have a much narrower aspect than their cell.
                // Use explicit logical dimensions so the image's intrinsic layout
                // cannot grow the child beyond the shared paper.
                let size=image.size(0);
                let (sw,sh)=(size.width.0 as f32,size.height.0 as f32);
                let (cw,ch)=(f32::from(cell.w),f32::from(cell.h));
                let scale=(cw/sw).min(ch/sh);
                let (width,height)=(sw*scale,sh*scale);
                let render=img(image).absolute().flex_none()
                    .left(px((cw-width)*0.5*k)).top(px((ch-height)*0.5*k))
                    .w(px(width*k)).h(px(height*k)).rounded(px(width.min(height)*k*0.12)).object_fit(ObjectFit::Fill);
                body=body.child(place(cell).overflow_hidden().child(render));
            } else {
                body=body.child(place(cell).child(img(image).size_full().object_fit(ObjectFit::Fill)));
            }
        }
        let three_file_cards = count == 0 && inserts.len() == 3 && inserts.iter().all(|(is_dir, _)| !is_dir);
        for (i, (is_dir,suffix)) in inserts.into_iter().enumerate() {
            if let Some(spec)=plan.spec(count+i) {
                let mut cell=spec.rect();
                if three_file_cards && i == 2 {
                    // Expose the badge on the middle sheet while preserving the third
                    // sheet's dimensions, local badge anchor and position behind the lid.
                    cell.x += (plan.physical() * 2.5 / 64.).round() as u16;
                }
                let side=f32::from(cell.w.min(cell.h))*k;
                // Seat the narrow front card just below the rim, even on
                // fractional DPI, so no sliver of the middle sheet shows below it.
                let drop = edge * if count + i == 2 && !is_dir { 2.5 } else { 1.35 } / 64.;
                let holder=place(cell).flex().justify_center().items_start().pt(px(drop));
                if !is_dir && fm_preview::thumbnails::bundled_file_kind(suffix) == "video"
                    && let Some(poster) = &snapshot.folder_poster {
                    let size = poster.raw.size(0);
                    let texture = spec.texture_spec(size.width.0 as u32, size.height.0 as u32)
                        .and_then(|s| poster.folder_cover_v4(s, window));
                    body = if let Some(frame) = texture {
                        body.child(place(cell).child(img(frame).size_full().object_fit(ObjectFit::Fill)))
                    } else {
                        body.child(holder.overflow_hidden().child(img(poster.raw.clone())
                            .w(px(side)).h(px(side)).object_fit(ObjectFit::Contain)))
                    };
                } else if is_dir {
                    body=body.child(holder.child(child_folder(side)));
                } else {
                    // Keep one unbroken square of artwork behind the folder front.
                    body=body.child(holder.child(ui_icons::folder_insert_icon(false,suffix,side,spec.tilt(),false)));
                }
            }
        }
        return body.child(front());
    }
}
