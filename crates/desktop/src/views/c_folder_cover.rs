//! C deep folder sleeve: real photo pixels extend all the way down the
//! panel. The unmodified C front SVG is the only foreground occluder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect { pub x:u16,pub y:u16,pub w:u16,pub h:u16 }
impl Rect {
    fn area(self)->u32 { u32::from(self.w)*u32::from(self.h) }
    fn board(x:f64,y:f64,r:f64,b:f64,physical:u16)->Option<Self>{
        let z=f64::from(physical)/64.0;
        let (x,y,r,b)=((x*z).ceil() as u16,(y*z).ceil() as u16,(r*z).floor() as u16,(b*z).floor() as u16);
        (r>x && b>y).then(|| Self{x,y,w:r-x,h:b-y})
    }

}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Spec { physical:u16, rect:Rect, lower:bool, multi_peek:u16, tilt:i8 }
impl Spec{
    pub fn physical(self)->f32{f32::from(self.physical)}
    pub fn rect(self)->Rect{self.rect}
    pub fn is_lower(self)->bool{self.lower}
    pub fn fitted(self,w:u32,h:u32,allow_crop:bool)->Fit{
        if self.multi_peek != 0 {
            let under_tab=f64::from(self.rect.x)*64.0/f64::from(self.physical)<=16.0;
            return fit_multi(self.rect,self.multi_peek,w,h,allow_crop,under_tab);
        }
        fit(self.rect,w,h,allow_crop,self.lower)
    }
    pub fn raw_bounds(self,w:u32,h:u32)->Rect{
        let f=self.fitted(w,h,false);let r=self.rect;
        let x=(f.x0.round() as u16).min(r.w-1);
        let y=(f.y0.floor() as u16).min(r.h-1);
        let right=(f.x1.round() as u16).clamp(x+1,r.w);
        let bottom=(f.y1.ceil() as u16).clamp(y+1,r.h);
        Rect{x:r.x+x,y:r.y+y,w:right-x,h:bottom-y}
    }
    pub fn fits_derivative_budget(self,w:u32,h:u32)->bool{self.rect.area()<=w.saturating_mul(h)}
}
pub(super) struct Plan { cells:[Option<Spec>;3], physical:u16 }
impl Plan {
    pub fn new(edge:f32,dpi:f32,sizes:&[(u32,u32)])->Option<Self>{
        if !edge.is_finite() || !(48.0..=256.0).contains(&edge) || !dpi.is_finite() || dpi<=0.
            || sizes.is_empty() || sizes.len()>3 || sizes.iter().any(|&(w,h)|!dimensions_ok(w,h)) {return None;}
        let physical=(edge*dpi).ceil().clamp(1.,500.) as u16;
        // All inserts reach below the actual curved pocket rim. Their exposed
        // widths overlap in source order; no background paper or fake lower rail.
        let art:&[(f64,f64,f64,i8,f64)]=match sizes.len() {
            1=>&[(15.8,16.1,55.6,0,23.)],
            2=>&[(6.7,13.6,39.8,-6,15.),(27.3,15.8,57.5,6,23.)],
            _=>&[(6.1,12.9,35.6,-6,13.),(20.0,15.6,47.0,0,18.),(32.5,16.5,57.5,6,23.)],
        };
        let mut cells=[None;3];
        for(i,&(left,top,right,tilt,reveal))in art.iter().enumerate(){
            let rect=Rect::board(left,top,right,52.4,physical)?;
            let peek=(reveal*f64::from(physical)/64.).round().clamp(1.,f64::from(rect.h)) as u16;
            cells[i]=Some(Spec{physical,rect,lower:true,multi_peek:peek,tilt});
        }
        Some(Self{cells,physical})
    }
    pub fn spec(&self,index:usize)->Option<Spec>{self.cells.get(index).copied().flatten()}
    pub fn physical(&self)->f32{f32::from(self.physical)}
}
impl Spec {
    pub fn tilt(self)->i8{self.tilt}
    /// Preserve the one-derivative reservation. For large drawing sizes use
    /// a bounded texture and let GPUI scale it; tiny extreme inputs retain
    /// the original native-texture path.
    pub fn texture_spec(mut self,w:u32,h:u32)->Option<Self>{
        let area=w.checked_mul(h)?;
        if self.fits_derivative_budget(w,h){return Some(self);}
        if area<256{return None;}
        let ratio=(f64::from(area)/f64::from(self.rect.area())).sqrt();
        let bounded=|v:u16| (f64::from(v)*ratio).floor().max(1.) as u16;
        self.rect=Rect{x:bounded(self.rect.x),y:bounded(self.rect.y),w:bounded(self.rect.w),h:bounded(self.rect.h)};
        self.multi_peek=bounded(self.multi_peek).min(self.rect.h);
        self.physical=bounded(self.physical);
        self.fits_derivative_budget(w,h).then_some(self)
    }
}
fn dimensions_ok(w:u32,h:u32)->bool{(1..=500).contains(&w)&&(1..=500).contains(&h)&&w*h<=250_000}
#[derive(Clone,Copy)]
pub(super) struct Fit{
    pub x0:f64,pub y0:f64,pub x1:f64,pub y1:f64,
    ox:f64,oy:f64,scale:f64,
}
impl Fit{
    pub fn source_x(self,x:f64,w:u32)->f64{((x-self.ox)/self.scale).clamp(0.,f64::from(w))}
    pub fn source_y(self,y:f64,h:u32)->f64{((y-self.oy)/self.scale).clamp(0.,f64::from(h))}
}
fn fit(r:Rect,w:u32,h:u32,allow_crop:bool,lower:bool)->Fit{
    let (rw,rh,w,h)=(f64::from(r.w),f64::from(r.h),f64::from(w),f64::from(h));
    let (sx,sy)=(rw/w,rh/h);
    let (contain,cover)=(sx.min(sy),sx.max(sy));
    let ratio=w/h;
    // In typical opaque photos the actual print spans the page height,
    // including the hidden region. On extreme aspects/alpha prefer honest
    // containment rather than pretending a stretched solid is a photograph.
    let ordinary=(0.27..=3.7).contains(&ratio);
    let keep=if ordinary{0.43}else{0.84};
    let scale=if allow_crop && lower && ordinary {cover}
              else if allow_crop {cover.min(contain/keep)}
              else {contain};
    let (ox,center_y)=((rw-w*scale)*0.5,(rh-h*scale)*0.5);
    // Do not seat narrow, letterboxed content entirely under the front.
    // A bounded upward gutter is only for exceptional source shape/alpha.
    let oy=if lower && h*scale<rh {center_y.min(rh*0.22)}else{center_y};
    Fit{x0:ox.max(0.),y0:oy.max(0.),
        x1:(ox+w*scale).min(rw),y1:(oy+h*scale).min(rh),ox,oy,scale}
}
/// Frame for what the person actually sees: the upper portion of a
/// full-depth photo. Both axes have one affine scale (never stretch a photo
/// or paint fake photo at the floor). Avoid sacrificing recognizable lower
/// source details just to have mostly sky at the mouth.
fn fit_multi(r:Rect,peek:u16,w:u32,h:u32,allow_crop:bool,under_tab:bool)->Fit{
    let (rw,rh,sw,sh)=(f64::from(r.w),f64::from(r.h),f64::from(w),f64::from(h));
    let vis=f64::from(peek);
    let sx=rw/sw;let sy=rh/sh;
    let ratio=sw/sh;
    let ordinary=(0.27..=3.7).contains(&ratio);
    let historical=fit(r,w,h,allow_crop,true);
    if !ordinary || !allow_crop {
        let mut f=historical;
        // Extremely wide/tall, transparent or tiny inputs are contained in
        // the exposed space; don't hide a legitimate source under the front.
        let shown=vis.min(rh);
        let scale=historical.scale.min(shown/sh);
        f.scale=scale;
        f.ox=(rw-sw*scale)*0.5;
        f.oy=(shown-sh*scale)*0.44;
        f.x0=f.ox.max(0.);f.x1=(f.ox+sw*scale).min(rw);
        f.y0=f.oy.max(0.);f.y1=(f.oy+sh*scale).min(rh);
        return f;
    }
    let y_subject=if ratio>1.1{0.355}else{0.395};
    let target=vis*0.51;
    // Leave genuine trailing source behind the front. Limit the shift so a
    // small reveal doesn't cause a huge crop of the photograph.
    let scale=sx.max(sy).max(((rh-target)/(sh*(1.-y_subject))).min(sy*1.24));
    // Dividing rounds the required cover scale. Multiplying that rounded
    // value by a source dimension can undershoot the integer cell (e.g.
    // 85 * (98 / 85.0)). Round upward once only if either axis falls short,
    // so both placement intervals stay valid without clipping a source edge.
    let scale = if sw * scale < rw || sh * scale < rh {
        scale.next_up()
    } else {
        scale
    };
    // The left rear tab opens farther toward its right side. Favor that
    // room rather than centering the important part of a wide snapshot
    // against the side that the slant immediately hides.
    let horizontal_anchor=if under_tab && ratio>1.12{0.41}else{0.50};
    let ox=(rw-sw*scale)*horizontal_anchor;
    let oy=(target-y_subject*sh*scale).clamp(rh-sh*scale,0.);
    Fit{x0:0.,y0:0.,x1:rw,y1:rh,ox,oy,scale}
}
pub(super) struct Raster{pub w:u32,pub h:u32,pub bgra:Vec<u8>}

fn integrate(bgra:&[u8],w:u32,h:u32,x0:f64,y0:f64,x1:f64,y1:f64,area_scale:f64) -> [u8;4] {
    // Pixel-area resampling uses the complete continuous source interval, no
    // center-crop or half-pixel border exclusion; convert premult -> straight BGRA.
    let lo_x=(x0.floor() as u32).min(w-1);
    let lo_y=(y0.floor() as u32).min(h-1);
    let hi_x=(x1.ceil() as u32).min(w);
    let hi_y=(y1.ceil() as u32).min(h);
    let mut p=[0.0;4];
    for y in lo_y..hi_y {
        let vy=(y1.min(f64::from(y+1))-y0.max(f64::from(y))).max(0.0);
        for x in lo_x..hi_x {
            let vx=(x1.min(f64::from(x+1))-x0.max(f64::from(x))).max(0.0);
            let i=((y*w+x)*4) as usize;
            let a=f64::from(bgra[i+3])*vx*vy;
            for c in 0..3 { p[c]+=f64::from(bgra[i+c])*a; }
            p[3]+=a;
        }
    }
    // Straight BGRA for the existing GPUI image path. Source alpha remains
    // transparent down to the actual folder back instead of acquiring a matte.
    if p[3] <= 0. { return [0; 4]; }
    let byte=|v:f64| v.round().clamp(0.,255.) as u8;
    [byte(p[0]/p[3]),byte(p[1]/p[3]),byte(p[2]/p[3]),byte(p[3]*area_scale)]
}

/// At most one derivative no larger than its source. Tiny images use the
/// raw GPUI Contain pathway inside this *already safe rectangular viewport*.
pub(super) fn raster(w:u32,h:u32,bgra:&[u8],spec:Spec) -> Option<Raster> {
    if !dimensions_ok(w,h) || bgra.len() != (w*h*4) as usize
        || !spec.fits_derivative_budget(w,h) { return None; }
    let r=spec.rect();
    let mut any_visible=false;
    let mut entirely_opaque=true;
    for p in bgra.chunks_exact(4) {
        any_visible|=p[3]>0;
        entirely_opaque&=p[3]==255;
    }
    if !any_visible {return None;}
    // Never trim a transparent PNG's meaningful content at an extreme edge.
    let (width,height)=(u32::from(r.w),u32::from(r.h));
    let (sin,cos)=f64::from(spec.tilt).to_radians().sin_cos();
    // Leave just enough transparent room for the tilted corners. Apply the
    // inverse pose once per destination pixel, retain the area-integrating
    // source filter, and never paint a white matte outside the photo.
    let pad_x=(sin.abs()*f64::from(r.h)*0.5).ceil() as u16;
    let pad_y=(sin.abs()*f64::from(r.w)*0.5).ceil() as u16;
    let mut local=spec;
    local.rect.w=r.w.saturating_sub(2*pad_x).max(1);
    local.rect.h=r.h.saturating_sub(2*pad_y).max(1);
    local.multi_peek=local.multi_peek.min(local.rect.h);
    let f=local.fitted(w,h,entirely_opaque);
    let radius=((f.x1-f.x0).min(f.y1-f.y0)*0.12).min(f64::from(spec.physical)*0.035);
    let mut out=Vec::with_capacity((width*height*4) as usize);
    let mut visible=false;
    let (cx,cy)=(f64::from(width)*0.5,f64::from(height)*0.5);
    for y in 0..height {
        let dy=f64::from(y)+0.5-cy;
        for x in 0..width {
            let dx=f64::from(x)+0.5-cx;
            let px=cos*dx+sin*dy+f64::from(local.rect.w)*0.5;
            let py=cos*dy-sin*dx+f64::from(local.rect.h)*0.5;
            let (dx0,dx1)=((px-0.5).max(f.x0),(px+0.5).min(f.x1));
            let (dy0,dy1)=((py-0.5).max(f.y0),(py+0.5).min(f.y1));
            if dx0>=dx1 || dy0>=dy1 {
                out.extend([0;4]);
                continue;
            }
            let to_x=|d:f64|f.source_x(d,w);
            let to_y=|d:f64|f.source_y(d,h);
            let sx0=to_x(dx0); let sx1=to_x(dx1);
            let sy0=to_y(dy0); let sy1=to_y(dy1);
            let mut p=integrate(bgra,w,h,sx0,sy0,sx1,sy1,f.scale*f.scale);
            let px=(dx0+dx1)*0.5;
            let py=(dy0+dy1)*0.5;
            let corner_x=(radius-(px-f.x0).min(f.x1-px)).max(0.);
            let corner_y=(radius-(py-f.y0).min(f.y1-py)).max(0.);
            if corner_x>0. && corner_y>0. {
                let coverage=(radius+0.5-corner_x.hypot(corner_y)).clamp(0.,1.);
                p[3]=(f64::from(p[3])*coverage).round() as u8;
            }
            visible|=p[3]>0;
            out.extend(p);
        }
    }
    visible.then_some(Raster { w:width,h:height,bgra:out })
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn real_items_fan_above_the_pocket_with_no_fourth_slot(){
    for dip in [48.,96.,192.] {for scale in [1.,1.25,1.5,2.] {for count in 1..=3 {
      let sizes=[(128,85),(85,128),(113,113)];let p=Plan::new(dip,scale,&sizes[..count]).unwrap();
      for i in 0..count{
        let spec=p.spec(i).unwrap();let r=spec.rect();
        assert_eq!(spec.tilt(),match(count,i){(1,_)|(3,1)=>0,(_,0)=>-6,_=>6});
        assert!(spec.is_lower() && r.y+r.h>=p.physical*4/5);
        if i>0{let prev=p.spec(i-1).unwrap().rect();assert!(r.x>prev.x && r.x<prev.x+prev.w && r.x+r.w>prev.x+prev.w);}
        let (w,h)=sizes[i];let t=spec.texture_spec(w,h).unwrap();assert!(t.rect().area()<=w*h);
      }
      assert!(p.spec(count).is_none());
    }}}
 }
 #[test] fn tiny_cover_roundoff_keeps_both_placement_intervals_valid() {
    // The 49px slot is from the original three-photo layout at 97 physical
    // pixels. The 98px slot reproduces the Windows failure at 200% DPI.
    for (width, height, peek, source_w, source_h) in [
        (22, 49, 35, 128, 85), (44, 98, 69, 128, 85), (98, 44, 40, 85, 128),
    ] {
        let rect = Rect { x: 0, y: 0, w: width, h: height };
        let fit = fit_multi(rect, peek, source_w, source_h, true, false);
        let left = f64::from(width) - f64::from(source_w) * fit.scale;
        let top = f64::from(height) - f64::from(source_h) * fit.scale;
        assert!((left..=0.0).contains(&fit.ox));
        assert!((top..=0.0).contains(&fit.oy));
    }
 }
 #[test] fn extreme_aspects_and_transparency_limit_crop(){
    for (w,h,m) in [(499,3,0.84),(83,211,0.18),(211,83,0.18)]{
      let v=Plan::new(96.,2.,&[(w,h)]).unwrap();
      let spec=v.spec(0).unwrap();
      let f=spec.fitted(w,h,true);
      let kept=(f.source_x(f.x1,w)-f.source_x(f.x0,w))/f64::from(w)
        *(f.source_y(f.y1,h)-f.source_y(f.y0,h))/f64::from(h);
      assert!(kept>=m-1e-9);
      let clean=spec.fitted(w,h,false);
      assert!(clean.source_x(clean.x0,w)<1e-6 && clean.source_y(clean.y0,h)<1e-6);
      assert!((clean.source_x(clean.x1,w)-f64::from(w)).abs()<1e-6);
    }
 }
 #[test] fn painted_area_stays_rectangular_and_within_source_budget(){
    let v=Plan::new(96.,2.,&[(83,211),(113,113),(211,83)]).unwrap();
    let s=v.spec(0).unwrap();
    let a=[0_u8,40,185,255].repeat(83*211);
    let small=raster(83,211,&a,s).unwrap();
    assert!(small.w*small.h<=83*211);
    assert!(small.bgra.chunks_exact(4).any(|p|p==[0,40,185,255]));
    assert!(raster(83,211,&vec![0;83*211*4],s).is_none());
 }
}
