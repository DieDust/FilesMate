//! Helper-STA-only lazy identities. Handles never cross IPC.
use super::Item;
use std::{collections::{BTreeMap,BTreeSet}, ops::Range};
pub const MAX_DEPTH:usize=16;
pub const MAX_NODES:usize=4096;
pub const MAX_ROWS:usize=128;
pub trait Driver{
 fn read(&self,menu:usize,position:u32)->Result<(Item,usize),String>;
 fn icon(&self, _menu: usize, _position: u32) -> Option<super::MenuIcon> { None }
 fn count(&self,menu:usize)->Result<usize,String>;
 fn init(&self,menu:usize,parent_position:u32,command_ids:Range<u32>)->Result<(),String>;
 fn uninit(&self,menu:usize);
}
#[derive(Clone)]struct Node{parent:Option<u32>,menu:usize,position:u32,child:usize,item:Item,depth:usize}
#[derive(Clone,Debug)]pub struct Branch{pub items:Vec<(u32,Item)>,pub truncated:bool}
pub struct Projection{root:usize,nodes:BTreeMap<u32,Node>,branches:BTreeMap<u32,Branch>,initialized:Vec<usize>,next:u32,closed:bool}
fn same(a:&Item,b:&Item)->bool{a.id==b.id&&a.label==b.label&&a.submenu==b.submenu&&a.enabled==b.enabled&&a.separator==b.separator&&a.owner_drawn==b.owner_drawn}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub offset: u32,
    pub live_node: Option<u32>,
}

fn offset(item: &Item, first: u32, allocated: u32) -> Option<u32> {
    item.id.checked_sub(first).filter(|offset| *offset < allocated)
}

fn owner_drawn_candidate(item: &Item, first: u32, allocated: u32) -> bool {
    item.owner_drawn && item.enabled && !item.submenu && !item.separator
        && item.has_owner_drawn_caption() && offset(item, first, allocated).is_some()
}

// Inspect the currently constructed tree without initializing unopened branches.
// Ambiguous IDs (including disabled duplicates) cannot become projected commands.
fn command_inventory(root: usize, driver: &impl Driver) -> Result<BTreeMap<u32, Option<Item>>, String> {
    let mut pending = vec![(root, 1)];
    let mut visited = BTreeSet::new();
    let mut seen_rows = 0;
    let mut commands = BTreeMap::new();
    while let Some((menu, depth)) = pending.pop() {
        if depth > MAX_DEPTH || !visited.insert(menu) {
            return Err("Native submenu graph is ambiguous".into());
        }
        let count = driver.count(menu)?;
        if count > MAX_NODES - seen_rows {
            return Err("Native menu exceeds the identity check budget".into());
        }
        seen_rows += count;
        for position in 0..count {
            let (item, child) = driver.read(menu, position as u32)?;
            if child != 0 {
                pending.push((child, depth + 1));
            } else if !item.separator {
                commands.entry(item.id).and_modify(|entry| *entry = None).or_insert(Some(item));
            }
        }
    }
    Ok(commands)
}

fn matches_unique_command(commands: &BTreeMap<u32, Option<Item>>, item: &Item) -> bool {
    commands.get(&item.id).and_then(Option::as_ref).is_some_and(|current| same(item, current))
}

pub fn admit_owner_drawn_text<'a>(
    root: usize,
    items: impl IntoIterator<Item = &'a mut Item>,
    first: u32,
    allocated: u32,
    driver: &impl Driver,
) {
    let mut candidates = Vec::new();
    for item in items {
        item.owner_drawn_text = false;
        if owner_drawn_candidate(item, first, allocated) {
            candidates.push(item);
        }
    }
    if candidates.is_empty() {
        return;
    }
    if let Ok(commands) = command_inventory(root, driver) {
        for item in candidates {
            item.owner_drawn_text = matches_unique_command(&commands, item);
        }
    }
}
/// An announced batch is appended in the real HMENU after the Shell-owned
/// roots, but appears at the front of the compact menu. Preserve the physical
/// position for every re-read, init message, artwork lookup and native choice.
#[derive(Clone, Copy, Default)]
pub(super) struct RootOrder {
    classic: u32,
    leading: u32,
}

impl RootOrder {
    pub(super) fn prioritize(classic: u32, leading: u32) -> Result<Self, String> {
        classic
            .checked_add(leading)
            .ok_or("Invalid root menu count")?;
        Ok(Self { classic, leading })
    }
    pub(super) fn position(self, row: u32) -> u32 {
        if row < self.leading {
            self.classic + row
        } else if row < self.classic + self.leading {
            row - self.leading
        } else {
            row
        }
    }
}

impl Projection{
 #[cfg(test)]
 pub fn new(root:usize,items:&[Item],d:&impl Driver)->Result<Self,String>{
  Self::ordered(root,items,d,RootOrder::default())
 }
 pub(super) fn ordered(root:usize,items:&[Item],d:&impl Driver,order:RootOrder)->Result<Self,String>{
  let mut s=Self{root,nodes:BTreeMap::new(),branches:BTreeMap::new(),initialized:Vec::new(),next:MAX_ROWS as u32,closed:false};
  s.append_ordered(items,d,order)?;
  Ok(s)
 }
 pub fn append_root_items(&mut self, items: &[Item], driver: &impl Driver) -> Result<(), String> {
  self.append_ordered(items,driver,RootOrder::default())
 }
 fn append_ordered(&mut self, items: &[Item], driver: &impl Driver,order:RootOrder) -> Result<(), String> {
  let start = self.nodes.range(..MAX_ROWS as u32).count();
  if self.closed || start + items.len() > MAX_ROWS || self.nodes.len() + items.len() > MAX_NODES {
   return Err("Root row budget exceeded or projection closed".into());
  }
  let mut additions = Vec::with_capacity(items.len());
  for (row, expected) in (start as u32..).zip(items) {
   let position = order.position(row);
   let (mut item, child) = driver.read(self.root, position)?;
   if !same(expected, &item) { return Err("Root changed during capture".into()); }
   item.owner_drawn_text = expected.owner_drawn_text;
   additions.push((row, Node {parent: None, menu: self.root, position, child, item, depth: 1}));
  }
  self.nodes.extend(additions);
  Ok(())
 }
 fn current(&self,id:u32,d:&impl Driver)->Result<Node,String>{
  if self.closed{return Err("Projection closed".into());}let n=self.nodes.get(&id).ok_or("Unknown projected entry")?.clone();
  let mut cursor=Some(id);let mut visited=BTreeSet::new();
  while let Some(key)=cursor{if !visited.insert(key)||visited.len()>MAX_DEPTH{return Err("Invalid ancestry".into());}
   let n=self.nodes.get(&key).ok_or("Missing projected parent")?;let(item,child)=d.read(n.menu,n.position)?;
   if !same(&n.item,&item)||child!=n.child||!item.enabled||item.separator{return Err("Menu changed or unavailable".into());}cursor=n.parent;}
  Ok(n)
 }
 pub fn expand(&mut self,id:u32,first:u32,allocated:u32,d:&impl Driver)->Result<Branch,String>{
  let n=self.current(id,d)?;if !n.item.submenu||n.child==0{return Err("Not a submenu".into());}
  if let Some(b)=self.branches.get(&id){return Ok(b.clone());}
  if n.depth>=MAX_DEPTH||self.nodes.len()>=MAX_NODES{return Err("Projection budget reached; use complete Windows menu".into());}
  if self.initialized.contains(&n.child)||self.nodes.values().any(|p|p.menu==n.child){return Err("Cyclic or aliased submenu; use complete Windows menu".into());}
  if let Err(e)=d.init(n.child,n.position,first..first+allocated){d.uninit(n.child);return Err(e);}
  let captured=(||{self.current(id,d)?;let total=d.count(n.child)?;let take=total.min(MAX_ROWS).min(MAX_NODES-self.nodes.len());let mut rows=Vec::with_capacity(take);let mut text_bytes=0usize;
   for position in 0..take{let(item,child)=d.read(n.child,position as u32)?;text_bytes+=item.label.len();if item.label.len()>8192||text_bytes>128*1024{break;}let key=self.next.checked_add(position as u32).ok_or("IDs exhausted")?;
    rows.push((key,Node{parent:Some(id),menu:n.child,position:position as u32,child,item,depth:n.depth+1}));}
   self.current(id,d)?;Ok::<_,String>((total,rows))})();
  let(total,mut rows)=match captured{Ok(v)=>v,Err(e)=>{d.uninit(n.child);return Err(e)}};
  admit_owner_drawn_text(self.root, rows.iter_mut().map(|(_, node)| &mut node.item), first, allocated, d);
  let mut bytes_left = super::protocol::MENU_ICON_BYTES;
  for (_, row) in &mut rows {
   if bytes_left == 0 { break; }
   if row.item.separator { continue; }
   if let Some(icon) = d.icon(row.menu, row.position).filter(|icon| icon.bgra.len() <= bytes_left) {
    bytes_left -= icon.bgra.len();
    row.item.icon = Some(icon);
   }
  }
  let branch=Branch{truncated:total>rows.len(),items:rows.iter().map(|(i,n)|(*i,n.item.clone())).collect()};
  self.next+=rows.len()as u32;self.nodes.extend(rows);self.initialized.push(n.child);self.branches.insert(id,branch.clone());Ok(branch)
 }
 pub fn select(&self, id: u32, allocated: u32, first: u32, driver: &impl Driver) -> Result<Selection, String> {
    let node = self.current(id, driver)?;
    if node.item.submenu || node.item.label.trim().is_empty() {
        return Err("Entry requires complete Windows menu".into());
    }
    let offset = offset(&node.item, first, allocated).ok_or("Command outside allocation")?;
    if node.item.owner_drawn
        && (!node.item.owner_drawn_text || !owner_drawn_candidate(&node.item, first, allocated))
    {
        return Err("Entry requires complete Windows menu".into());
    }
    // Closing the initialized submenu may remove or reuse its command ID.
    // Keep its ancestry alive until the accepted item has been invoked.
    let live_node = if node.parent.is_some() || node.item.owner_drawn {
        if !matches_unique_command(&command_inventory(self.root, driver)?, &node.item) {
            return Err("Entry requires complete Windows menu".into());
        }
        self.current(id, driver)?;
        Some(id)
    } else {
        None
    };
    Ok(Selection { offset, live_node })
 }

 pub fn revalidate_live_selection(
    &self, node: u32, offset: u32, allocated: u32, first: u32, driver: &impl Driver,
 ) -> Result<(), String> {
    let selection = self.select(node, allocated, first, driver)?;
    if selection.live_node != Some(node) || selection.offset != offset {
        return Err("The selected native menu command changed".into());
    }
    Ok(())
 }
 pub fn close(&mut self,d:&impl Driver){if self.closed{return;}self.closed=true;for h in self.initialized.drain(..).rev(){d.uninit(h);}self.nodes.clear();self.branches.clear();}
}

#[cfg(test)]
mod ordered_tests {
    use super::*;

    fn item(id: u32) -> Item {
        Item {
            id,
            label: format!("row {id}"),
            enabled: true,
            checked: false,
            separator: false,
            owner_drawn: false,
            owner_drawn_text: false,
            canonical_verb: None,
            package_class: None,
            icon: None,
            submenu: false,
        }
    }

    struct Menu {
        rows: Vec<(Item, usize)>,
        initialized_at: std::cell::Cell<Option<u32>>,
    }
    impl Driver for Menu {
        fn read(&self, menu: usize, position: u32) -> Result<(Item, usize), String> {
            if menu == 2 && position == 0 {
                return Ok((item(5), 0));
            }
            assert_eq!(menu, 1);
            self.rows
                .get(position as usize)
                .cloned()
                .ok_or("missing".into())
        }
        fn count(&self, menu: usize) -> Result<usize, String> {
            Ok(if menu == 1 { self.rows.len() } else { 1 })
        }
        fn init(&self, menu: usize, position: u32, _: Range<u32>) -> Result<(), String> {
            assert_eq!(menu, 2);
            self.initialized_at.set(Some(position));
            Ok(())
        }
        fn uninit(&self, menu: usize) {
            assert_eq!(menu, 2);
            self.initialized_at.set(None);
        }
    }
    #[test]
    fn visual_prefix_never_renumbers_native_commands_or_popup_positions() {
        let mut sub = item(0);
        sub.submenu = true;
        let mut driver = Menu {
            rows: vec![(item(1), 0), (item(2), 0), (sub.clone(), 2), (item(3), 0)],
            initialized_at: Default::default(),
        };
        let order = RootOrder::prioritize(2, 2).unwrap();
        let mut p =
            Projection::ordered(1, &[sub, item(3), item(1), item(2)], &driver, order).unwrap();
        let group = p.expand(0, 1, 5, &driver).unwrap();
        assert_eq!(driver.initialized_at.get(), Some(2));
        assert_eq!(group.items[0].0, 128);
        assert_eq!(p.select(128, 5, 1, &driver).unwrap().offset, 4);
        assert_eq!(p.select(1, 5, 1, &driver).unwrap().offset, 2);
        assert_eq!(p.select(2, 5, 1, &driver).unwrap().offset, 0);
        driver.rows.push((item(4), 0));
        p.append_root_items(&[item(4)], &driver).unwrap();
        assert_eq!(p.select(4, 5, 1, &driver).unwrap().offset, 3);
        driver.rows.swap(0, 2);
        assert!(p.select(128, 5, 1, &driver).is_err());
        assert!(p.select(2, 5, 1, &driver).is_err());
        p.close(&driver);
        assert_eq!(driver.initialized_at.get(), None);
    }
    #[test]
    fn truncated_compact_view_does_not_lose_announced_packages() {
        let order = RootOrder::prioritize(191, 5).unwrap();
        assert_eq!(order.position(0), 191);
        assert_eq!(order.position(4), 195);
        assert_eq!(order.position(5), 0);
        assert_eq!(order.position(127), 122);
        assert_eq!(order.position(196), 196);
        assert_eq!(
            (0..196)
                .map(|i| order.position(i))
                .collect::<BTreeSet<_>>()
                .len(),
            196
        );
        assert!(RootOrder::prioritize(u32::MAX, 1).is_err());
    }
}
