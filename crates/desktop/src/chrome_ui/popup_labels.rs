//! Field direction is a property of the selected ordering, not its UI surface.
pub(crate) fn direction_labels(column:&str)->(&'static str,&'static str){
    match column {
        "size"|"name_length"=>("小 → 大","大 → 小"),
        "read_only"|"compressed"=>("否 → 是","是 → 否"),
        "modified"|"created"|"accessed"=>("旧 → 新","新 → 旧"),
        _=>("A → Z","Z → A"),
    }
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn directions_follow_the_field(){
        assert_eq!(direction_labels("name"),("A → Z","Z → A"));
        assert_eq!(direction_labels("size"),("小 → 大","大 → 小"));
        for key in ["modified","created","accessed"]{assert_eq!(direction_labels(key),("旧 → 新","新 → 旧"));}
        for key in ["type","extension","location","path"]{assert_eq!(direction_labels(key),("A → Z","Z → A"));}
    }
}
