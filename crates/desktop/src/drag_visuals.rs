//! Local drag affordances; hit regions belong to their existing semantic splitters.
use crate::*;
pub(crate) fn grip(t:&ThemeSnapshot, vertical:bool, focused:bool)->Div {
    let extent=(t.font_size*2.).clamp(20.,40.);
    div().flex_none().rounded(px(2.)).bg(rgb(if focused {t.text}else{t.muted}))
        .when(vertical,|d|d.w(px(1.)).h(px(extent)).max_h_full())
        .when(!vertical,|d|d.h(px(1.)).w(px(extent)).max_w_full())
        .opacity(if focused {0.65}else{0.22})
        .group_hover("resize-grip",|d|d.opacity(0.6))
}
pub(crate) fn record_hit(hit:crate::item_interaction::NameHit)->AnyElement {
    record_region(hit,|bounds,w|Some(bounds.intersect(&w.content_mask().bounds)))
}
pub(crate) fn record_directory_item_hit(hit:crate::item_interaction::NameHit,g:views::Geometry,layout:&columns::Layout,t:&ThemeSnapshot,spec:views::item_region::Spec)->AnyElement {
    let right=layout.right;let inset=t.gap*0.75;
    canvas(move |bounds,w,_|{
        let regions = clipped_item_regions(bounds, w, g, spec, right, inset);
        // This canvas precedes the content/icon canvases and owns the row's
        // complete body set. Later icon records only add uncovered real pixels.
        let mut hits=hit.borrow_mut();hits.clear();
        hits.extend(regions.iter().map(|r|Bounds::new(point(px(r.x),px(r.y)),size(px(r.w),px(r.h)))));
    },|_,_,_,_|{}).absolute().top_0().left_0().size_full().into_any_element()
}
/// Tooltip, cursor and drop targets use the same clipped regions as item presses.
pub(crate) fn directory_item_hint(
    geometry: views::Geometry,
    layout: &columns::Layout,
    theme: &ThemeSnapshot,
    spec: views::item_region::Spec,
    hint: Option<String>,
    enabled: bool,
) -> AnyElement {
    if !enabled {
        return div().into_any_element();
    }
    let hint_theme = std::rc::Rc::new(theme.clone());
    directory_item_regions(geometry, layout, theme, spec, "directory-item-hint", move |region| {
        let theme = hint_theme.clone();
        region.cursor_pointer().when_some(hint.clone(), |region, text| {
            region.tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                text: text.clone(),
                theme: (*theme).clone(),
            }).into())
        })
    })
}

pub(crate) fn directory_item_regions(
    geometry: views::Geometry,
    layout: &columns::Layout,
    theme: &ThemeSnapshot,
    spec: views::item_region::Spec,
    region_id: &'static str,
    configure: impl Fn(Stateful<Div>) -> Stateful<Div> + 'static,
) -> AnyElement {
    if !spec.icon_left.is_finite() {
        return div().into_any_element();
    }
    div().absolute().top_0().left_0().size_full().child(DirectoryItemRegions {
        geometry,
        right: layout.right,
        inset: theme.gap * 0.75,
        spec,
        region_id,
        configure: Box::new(configure),
    }).into_any_element()
}

struct DirectoryItemRegions {
    geometry: views::Geometry,
    right: f32,
    inset: f32,
    spec: views::item_region::Spec,
    region_id: &'static str,
    configure: Box<dyn Fn(Stateful<Div>) -> Stateful<Div>>,
}

impl IntoElement for DirectoryItemRegions {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for DirectoryItemRegions {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>,
        window: &mut Window, cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App,
    ) -> AnyElement {
        let regions = clipped_item_regions(bounds, window, self.geometry, self.spec, self.right, self.inset);
        let mut body = div().relative().size_full();
        for (index, region) in regions.iter().enumerate() {
            let element = div().id((self.region_id, index)).absolute()
                .left(px(region.x) - bounds.left()).top(px(region.y) - bounds.top())
                .w(px(region.w)).h(px(region.h));
            body = body.child((self.configure)(element));
        }
        let mut body = body.into_any_element();
        body.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
        body
    }

    fn paint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>,
        _: Bounds<Pixels>, _: &mut (), body: &mut AnyElement, window: &mut Window, cx: &mut App,
    ) {
        body.paint(window, cx);
    }
}

fn clipped_item_regions(
    bounds: Bounds<Pixels>, window: &Window, geometry: views::Geometry,
    spec: views::item_region::Spec, right: f32, inset: f32,
) -> views::item_region::Regions {
    use directory_marquee::input::Rect;
    let to_rect = |bounds: Bounds<Pixels>| Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        w: f32::from(bounds.size.width),
        h: f32::from(bounds.size.height),
    };
    views::item_region::regions(geometry, to_rect(bounds), to_rect(window.content_mask().bounds), spec, right, inset)
}

/// Drag imagery is derived only from captured rows, never a generic count card.
/// The operation itself continues to use FileDrag's actor/collection capture.
#[derive(Clone)]
pub(crate) struct FileIcon {pub name:String,pub directory:bool}
// GPUI positions a drag view using the pick offset of the entire source row.
// A compact preview needs its own hotspot, independent of where that row was held.
type Frame=std::sync::Arc<fm_platform_windows::native_drag::preview::Preview>;
pub(crate) type FrameSlot=std::rc::Rc<std::cell::RefCell<std::sync::Weak<fm_platform_windows::native_drag::preview::Preview>>>;
struct Prepared {frame:Frame,image:std::sync::Arc<RenderImage>}
pub(crate) struct FileDragGhost {drag:FileDrag,source_offset:Point<Pixels>,prepared:Option<Prepared>}

// All art comes from the exact bundled type/folder mapping used by the ordinary file list.
// The pinned GPUI 0.2.2 SVG-specific to_image_data branch exposes tiny-skia's original
// premultiplied RGBA bytes, not the straight BGRA used by its paintable image loader.
// Resize in premultiplied space. No file path access, live Shell lookups or new dependencies.
fn bundled_drag_icon(file:&FileIcon,dpi:u32,cx:&App)->Option<image::RgbaImage> {
    let name=crate::ui_icons::bundled_icon_path(&file.name,file.directory);
    let bytes=cx.asset_source().load(&name).ok()??;
    let decoded=gpui::Image::from_bytes(gpui::ImageFormat::Svg,bytes.into_owned()).to_image_data(cx.svg_renderer()).ok()?;
    let dim=decoded.size(0);let (w,h)=(u32::from(dim.width),u32::from(dim.height));
    if w==0||h==0||w>512||h>512{return None;}
    let src=image::RgbaImage::from_raw(w,h,decoded.as_bytes(0)?.to_vec())?;
    let edge=((16*dpi+48)/96).clamp(1,48);
    let longest=w.max(h);
    Some(image::imageops::resize(&src,(w*edge/longest).max(1),(h*edge/longest).max(1),image::imageops::FilterType::Triangle))
}
fn prepare(drag:&FileDrag,window:&Window,cx:&App)->Option<Prepared> {
    let dpi=((window.scale_factor()*96.).round() as u32).clamp(96,288);
    if !(1..=1024).contains(&drag.count){return None;}
    let file=drag.icons.first();
    let icon=file.and_then(|f|bundled_drag_icon(f,dpi,cx));
    let t=drag.theme.read(cx);
    let frame=std::sync::Arc::new(fm_platform_windows::native_drag::preview::compose(
        file.map_or("",|f|f.name.as_str()),drag.count,dpi,t.panel,t.border,t.text,
        icon.as_ref().map(|v|(v.width(),v.height(),v.as_raw().as_slice()))).ok()?);
    if !frame.validate(drag.count){return None;}
    // GPUI/DirectX blends SRC_ALPHA; match vendor's image loader (straight BGRA).
    // One bounded texture copy per gesture; rendering and the native handoff only clone Arcs.
    let image=texture_for(&frame)?;
    Some(Prepared{frame,image})
}
fn texture_for(frame:&fm_platform_windows::native_drag::preview::Preview)->Option<std::sync::Arc<RenderImage>> {
    let buf=image::RgbaImage::from_raw(frame.width,frame.height,frame.bgra.clone())?;
    Some(std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
pub(crate) fn file_drag_view(drag:&FileDrag,source_offset:Point<Pixels>,window:&mut Window,cx:&mut App)->Entity<FileDragGhost> {
    if let FileDragSource::Collection(reference) = &drag.source {
        drag.destination.capture(reference.files().to_vec());
    }
    // Prepare before the first paint: a fast pointer can cross the window before rendering.
    let prepared=prepare(drag,window,cx);
    *drag.preview.borrow_mut()=prepared.as_ref().map(|p|std::sync::Arc::downgrade(&p.frame)).unwrap_or_default();
    let drag=drag.clone();
    cx.new(|cx| {
        cx.on_release(|ghost:&mut FileDragGhost,cx| {
            if let Some(Prepared{image,..})=ghost.prepared.take(){App::defer(cx,move|cx|cx.drop_image(image,None));}
        }).detach();
        FileDragGhost{drag,source_offset,prepared}
    })
}
impl Render for FileDragGhost {
    fn render(&mut self,w:&mut Window,cx:&mut Context<Self>)->impl IntoElement {
        let offset=(f32::from(self.source_offset.x),f32::from(self.source_offset.y));
        let theme = self.drag.theme.read(cx);
        let target = self.drag.claim.valid().then(|| self.drag.destination.label(self.drag.count, w)).flatten();
        if let Some(Prepared{frame,image})=&self.prepared {
            let (w,h)=frame.logical_size();let scale=frame.dpi as f32/96.;
            let (x,y)=(offset.0-frame.hotspot.0 as f32/scale,offset.1-frame.hotspot.1 as f32/scale);
            return div().relative().w(px(w)).h(px(h)).flex_none().child(
                img(image.clone()).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).flex_none())
                .children(target.map(|label| destination_chip(label, x, y+h+4., theme)));
        }
        stack_drag_ghost(&self.drag.icons, self.drag.count, self.source_offset, target, theme)
    }
}

pub(crate) fn stack_drag_ghost(
    icons: &[FileIcon],
    count: usize,
    source_offset: Point<Pixels>,
    target: Option<String>,
    theme: &ThemeSnapshot,
) -> Div {
    let (x, y) = hotspot::translation((f32::from(source_offset.x), f32::from(source_offset.y)));
    let extent = stack_layers(count).saturating_sub(1) as f32 * 4.;
    div().relative().w(px(160. + extent)).h(px(32. + extent)).flex_none()
        .child(file_icon_stack(icons, count, theme).absolute().left(px(x)).top(px(y)))
        .children(target.map(|label| destination_chip(label, x, y + 36. + extent, theme)))
}

fn destination_chip(label: String, x: f32, y: f32, theme: &ThemeSnapshot) -> Div {
    div().absolute().left(px(x)).top(px(y)).max_w(px(280.)).whitespace_nowrap().truncate()
        .px(px(8.)).py(px(3.)).rounded(px(6.)).border_1().border_color(rgb(theme.border))
        .bg(rgb(theme.panel)).text_color(rgb(theme.text)).text_size(px(theme.font_size - 1.)).child(label)
}
// All values here are logical DIP. Windows input has already been divided by DPI;
// the renderer applies the current window scale once when painting the result.
mod hotspot {
    // Match the existing native drag image's logical hotspot without changing art.
    const POINTER_IN_IMAGE:(f32,f32)=(12.,10.);
    pub(super) fn translation(source_offset:(f32,f32))->(f32,f32) {
        (source_offset.0-POINTER_IN_IMAGE.0,source_offset.1-POINTER_IN_IMAGE.1)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn close(actual:(f32,f32),expected:(f32,f32)) {
            assert!((actual.0-expected.0).abs()<0.001,"x: {actual:?} != {expected:?}");
            assert!((actual.1-expected.1).abs()<0.001,"y: {actual:?} != {expected:?}");
        }
        #[test]
        fn long_or_reordered_rows_do_not_move_the_compact_ghost_away_from_pointer() {
            let pointer=(900.,410.);
            for held in [(12.,10.),(28.,14.),(640.,14.),(1400.,32.),(-18.5,7.25)] {
                let shift=translation(held);
                // GPUI root placement followed by our child placement.
                close((pointer.0-held.0+shift.0,pointer.1-held.1+shift.1),(888.,400.));
            }
        }
        #[test]
        fn hotspot_is_scaled_once_at_fractional_and_per_monitor_dpi() {
            for scale in [1.,1.25,1.5,1.75,2.,3.] {
                for held in [(28.,14.),(640.,14.),(1400.,32.)] {
                    let shift=translation(held);
                    close(((held.0-shift.0)*scale,(held.1-shift.1)*scale),(12.*scale,10.*scale));
                }
            }
        }
        #[test]
        fn moving_pointer_preserves_its_distance_from_the_whole_stack() {
            let held=(640.,14.);let shift=translation(held);
            for pointer in [(700.,300.),(1100.,540.),(-120.,-80.)] {
                let origin=(pointer.0-held.0+shift.0,pointer.1-held.1+shift.1);
                close((pointer.0-origin.0,pointer.1-origin.1),(12.,10.));
            }
        }
    }
}
impl Browser {
    pub(crate) fn directory_drag_icons(&self,one:Option<&Entry>)->Vec<FileIcon> {
        if let Some(entry)=one {return vec![FileIcon{name:entry.name.clone(),directory:entry.is_dir}];}
        self.tabs[self.active].cache.iter().filter(|(index,row)|self.directory_selection_is_fresh(**index)&&row.selected&&row.available).take(3)
            .map(|(_,row)|FileIcon{name:row.entry.name.clone(),directory:row.entry.is_dir}).collect()
    }
}
// Count comes from the captured selection, not the number of cached icon rows.
fn stack_layers(count:usize)->usize {count.min(3)}
pub(crate) fn file_icon_stack(files:&[FileIcon],count:usize,t:&ThemeSnapshot)->Div {
    let layers=stack_layers(count);
    let extent=layers.saturating_sub(1) as f32*4.;
    let mut stack=div().relative().w(px(160.+extent)).h(px(32.+extent)).flex_none();
    for layer in (0..layers).rev() {
        let offset=layer as f32*4.;
        let mut capsule=div().absolute().left(px(offset)).top(px(offset)).w(px(160.)).h(px(32.))
            .rounded_full().border_1().border_color(rgb(t.border)).bg(rgb(t.panel));
        if layer==0 {
            capsule=capsule.text_color(rgb(t.text)).text_size(px(12.)).flex().items_center().gap(px(7.)).px(px(10.));
            if let Some(file)=files.first(){
                capsule=capsule.child(crate::ui_icons::file_icon(&file.name,file.directory,16.))
                    .child(div().flex_1().min_w_0().truncate().child(file.name.clone()));
            }
            // Keep the real total outside the truncating filename.
            if count>1 {capsule=capsule.child(div().flex_none().child(count.to_string()));}
        }
        stack=stack.child(capsule);
    }
    stack
}

fn record_region(hit:crate::item_interaction::NameHit,region:impl Fn(Bounds<Pixels>,&Window)->Option<Bounds<Pixels>>+'static)->AnyElement {
    let previous=std::cell::Cell::new(None);
    canvas(move |bounds,w,_| {
        let clipped=region(bounds,w).filter(|b|b.size.width>px(0.)&&b.size.height>px(0.));
        let mut hits=hit.borrow_mut();
        if let Some(old)=previous.replace(clipped) {hits.retain(|b|*b!=old);}
        if let Some(clipped)=clipped {
            let rect=|b:Bounds<Pixels>|directory_marquee::input::Rect{x:f32::from(b.origin.x),y:f32::from(b.origin.y),w:f32::from(b.size.width),h:f32::from(b.size.height)};
            // The new body covers its icon. Keep the same union without spending
            // the bounded marquee region budget on nested duplicate rectangles.
            if !hits.iter().any(|b|rect(*b).covers(rect(clipped))) {
                hits.retain(|b|!rect(clipped).covers(rect(*b)));
                hits.push(clipped);
            }
        }
    },|_,_,_,_|{}).absolute().top_0().left_0().size_full().into_any_element()
}

#[cfg(test)]mod capsule_regression{use super::*;use ::core::prelude::v1::test;
#[test]
fn captured_count_owns_exactly_one_two_or_three_layers(){
    for (count,layers) in [(0,0),(1,1),(2,2),(3,3),(4,3),(1024,3),(usize::MAX,3)] {assert_eq!(stack_layers(count),layers);}
}
#[test]
fn compact_stack_bounds_include_every_layer(){
    let theme=ThemeSnapshot::new(Skin::Light,1);
    let files=vec![FileIcon{name:"owned.txt".into(),directory:false}];
    for (count,width,height) in [(1,160.,32.),(2,164.,36.),(3,168.,40.),(100,168.,40.)] {
        let mut ghost=file_icon_stack(&files,count,&theme);
        assert_eq!(ghost.style().size.width,Some(px(width).into()));
        assert_eq!(ghost.style().size.height,Some(px(height).into()));
    }
}
}


#[cfg(test)]
mod shared_surface_tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn gpui_texture_preserves_native_straight_bgra_including_antialiased_edges() {
        let frame=fm_platform_windows::native_drag::preview::compose("中文-report.txt",2,144,0xFAFBFC,0x95AFDA,0x13243C,None).unwrap();
        assert!(frame.bgra.chunks_exact(4).any(|p|p[3]>0&&p[3]<255));
        let image=texture_for(&frame).unwrap();
        assert_eq!(image.as_bytes(0).unwrap(),frame.bgra.as_slice());
    }
    #[test]
    fn pending_handoff_keeps_one_exact_frame_after_ghost_is_retired() {
        let frame=std::sync::Arc::new(fm_platform_windows::native_drag::preview::compose("owned.txt",3,120,0xFAFBFC,0x95AFDA,0x13243C,None).unwrap());
        let slot:FrameSlot=Default::default();*slot.borrow_mut()=std::sync::Arc::downgrade(&frame);
        let pending=slot.borrow().upgrade().unwrap();assert!(std::sync::Arc::ptr_eq(&pending,&frame));
        drop(frame);assert!(pending.validate(3));drop(pending);assert!(slot.borrow().upgrade().is_none());
    }
}
