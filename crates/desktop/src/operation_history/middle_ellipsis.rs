pub fn middle_ellipsis(value: &str, max_chars: usize) -> String {
    let chars = value.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars {
        return value.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let body = max_chars - 1;
    let tail = body.div_ceil(2);
    let head = body / 2;
    chars[..head]
        .iter()
        .chain(std::iter::once(&'…'))
        .chain(chars[chars.len() - tail..].iter())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::middle_ellipsis;

    #[test]
    fn keeps_path_head_and_tail_with_one_middle_ellipsis() {
        let shown = middle_ellipsis(r"C:\Users\Name\Documents\long-report-final.txt", 20);
        assert!(shown.starts_with(r"C:\Users"));
        assert!(shown.ends_with("final.txt"));
        assert_eq!(shown.chars().filter(|ch| *ch == '…').count(), 1);
        assert_eq!(shown.chars().count(), 20);
    }

    #[test]
    fn counts_unicode_scalars_without_cutting_the_suffix() {
        let shown = middle_ellipsis("D:\\项目\\季度报告\\完成.txt", 12);
        assert!(shown.starts_with("D:\\项"));
        assert!(shown.ends_with("完成.txt"));
        assert_eq!(shown.chars().count(), 12);
    }
}


/// Width-aware presentation only. Original paths remain the action/tooltip payload.
pub(crate) fn render(value:String,t:&fm_contracts::ThemeSnapshot)->gpui::AnyElement {
    use gpui::{prelude::*,*};
    let theme=t.clone();
    canvas(move |bounds,window,_| {
        let shape=|text:String| {
            let text:SharedString=text.into();
            let run=TextRun{len:text.len(),font:crate::ui_style::font(&theme),color:rgb(theme.text).into(),background_color:None,underline:None,strikethrough:None};
            window.text_system().shape_line(text,px(theme.details_font_size),&[run],None)
        };
        let full=shape(value.clone());
        if full.width<=bounds.size.width{return full;}
        let shown=fit_middle(&value,f32::from(bounds.size.width),|s|f32::from(shape(s.to_owned()).width));
        shape(shown)
    },move |bounds,line,window,cx| {let _=line.paint(bounds.origin,bounds.size.height,window,cx);}).size_full().into_any_element()
}

pub fn fit_middle(value:&str,width:f32,mut measure:impl FnMut(&str)->f32)->String {
    if !width.is_finite()||width<=0.{return String::new();}
    if measure(value)<=width{return value.to_owned();}
    let mut low=0;let mut high=value.chars().count();let mut best=String::new();
    while low<high {let mid=(low+high)/2;let text=middle_ellipsis(value,mid);
        if measure(&text)<=width{best=text;low=mid+1;}else{high=mid;}
    }
    best
}

#[cfg(test)]mod width_tests{
    use super::*;
    #[test]fn drive_unc_unicode_and_narrow_width_keep_both_ends(){
        for value in [r"C:\Users\long-folder\report.txt",r"\\server\share\deep-folder\report.txt",r"E:\项目\长文件夹\结果.txt"]{
            let shown=fit_middle(value,16.,|s|s.chars().count() as f32);
            assert!(shown.chars().count()<=16);assert!(shown.starts_with(&value.chars().take(3).collect::<String>()));assert!(shown.ends_with(".txt"));assert!(shown.contains('…'));
        }
        assert_eq!(fit_middle("abc",0.,|s|s.len() as f32),"");
        assert_eq!(fit_middle("abc",1.,|s|s.chars().count() as f32),"…");
    }
}
