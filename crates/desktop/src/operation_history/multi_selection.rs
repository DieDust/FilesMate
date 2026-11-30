use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MultiSelection<K: Ord + Clone> {
    selected: BTreeSet<K>,
}

impl<K: Ord + Clone> MultiSelection<K> {
    pub fn toggle_checkbox(&mut self,key:K)->bool{self.toggle(key,true)}

    pub fn toggle(&mut self, key: K, control: bool) -> bool {
        if control {
            if self.selected.remove(&key) {
                false
            } else {
                self.selected.insert(key);
                true
            }
        } else if self.selected.len() == 1 && self.selected.contains(&key) {
            self.selected.clear();
            false
        } else {
            self.selected.clear();
            self.selected.insert(key);
            true
        }
    }

    pub fn replace(&mut self, key: K) {
        self.selected.clear();
        self.selected.insert(key);
    }

    pub fn remove(&mut self, key: &K) -> bool {
        self.selected.remove(key)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.selected.contains(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &K> {
        self.selected.iter()
    }

    pub fn clear(&mut self) {
        self.selected.clear();
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::MultiSelection;

    #[test]
    fn control_click_adds_and_removes_without_replacing_other_items() {
        let mut selected = MultiSelection::default();
        assert!(selected.toggle(1, false));
        assert!(selected.toggle(2, true));
        assert!(selected.contains(&1));
        assert!(selected.contains(&2));
        assert!(!selected.toggle(2, true));
        assert!(selected.contains(&1));
        assert!(!selected.contains(&2));
    }

    #[test]
    fn ordinary_click_replaces_selection_and_reclick_collapses() {
        let mut selected = MultiSelection::default();
        selected.toggle(1, false);
        selected.toggle(2, true);
        selected.toggle(3, false);
        assert_eq!(selected.iter().copied().collect::<Vec<_>>(), [3]);
        assert!(!selected.toggle(3, false));
        assert!(selected.is_empty());
    }
}

#[cfg(test)]mod checkbox_tests{
 use super::*;
 #[test]fn independent_source_target_and_multiple_items_need_no_modifier(){
  let mut s=MultiSelection::default();
  for key in [(1,0),(1,1),(2,0),(2,1)]{assert!(s.toggle_checkbox(key));}
  assert_eq!(s.len(),4);assert!(!s.toggle_checkbox((1,0)));assert_eq!(s.len(),3);assert!(s.contains(&(2,1)));
 }
}
