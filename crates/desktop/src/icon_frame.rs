//! Straight BGRA preparation for icon textures, independent of Shell and GPUI.
//! Resample coverage and premultiplied color together, then restore straight color.
//! RGB in zero-alpha guard pixels is not visible; it prevents a black bilinear fringe.

pub(super) fn prepare(bytes: &[u8], width: usize, height: usize, edge: usize) -> Option<(usize, usize, Vec<u8>)> {
    let (w, h, mut out) = fm_platform_windows::system_icons::resample_bgra(bytes, width, height, edge)?;
    // Only immediately adjacent transparent texels receive RGB. Nonzero-alpha
    // pixels, including genuine Shell shadows, are unchanged by this step.
    let source = out.clone();
    for y in 0..h { for x in 0..w {
        let i = (y*w+x)*4;
        if source[i+3] != 0 { continue; }
        let mut color = [0u32; 3];
        let mut coverage = 0u32;
        for iy in y.saturating_sub(1)..=(y+1).min(h-1) {
            for ix in x.saturating_sub(1)..=(x+1).min(w-1) {
                let p = &source[(iy*w+ix)*4..][..4];
                coverage += p[3] as u32;
                for c in 0..3 { color[c] += p[c] as u32 * p[3] as u32; }
            }
        }
        for c in 0..3 { out[i+c] = if coverage == 0 { 0 } else { ((color[c]+coverage/2)/coverage) as u8 }; }
    }}
    Some((w,h,out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_black_does_not_darken_downsampled_color() {
        let (_,_,p)=prepare(&[10,100,240,255, 0,0,0,0],2,1,1).unwrap();
        assert_eq!(p,[10,100,240,128]);
    }
    #[test]
    fn padding_changes_rgb_only_and_keeps_real_shadow() {
        let input=[0,0,0,0, 20,40,60,32, 70,80,90,255];
        let (_,_,out)=prepare(&input,3,1,3).unwrap();
        assert_eq!(&out[0..4], &[20,40,60,0]);
        assert_eq!(&out[4..],&input[4..]);
    }
    #[test]
    fn transparent_white_matte_cannot_tint_covered_color() {
        let (_,_,p)=prepare(&[10,20,30,128, 255,255,255,0],2,1,1).unwrap();
        assert_eq!(p,[10,20,30,64]);
    }
    #[test]
    fn preserves_aspect_and_never_enlarges() {
        let source=[30,40,50,255].repeat(8);
        let (w,h,p)=prepare(&source,4,2,2).unwrap();
        assert_eq!((w,h),(2,1)); assert_eq!(p,[30,40,50,255].repeat(2));
        assert_eq!(prepare(&source,4,2,128).unwrap().0,4);
    }
    #[test]
    fn malformed_input_is_rejected_and_transparent_frame_stays_clear() {
        assert!(prepare(&[],0,0,16).is_none());
        assert!(prepare(&[0;4],2,2,16).is_none());
        assert!(prepare(&[0;4],1,1,257).is_none());
        assert_eq!(prepare(&[255,255,255,0],1,1,1).unwrap().2,[0,0,0,0]);
    }
}
