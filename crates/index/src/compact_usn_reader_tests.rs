use super::*;
use std::{collections::VecDeque, ffi::OsString, os::windows::ffi::OsStringExt};
fn observation(next: i64) -> Observation {
    Observation { volume: Volume { mount: PathBuf::from("C:\\"), guid: "\\\\?\\Volume{11111111-2222-3333-4444-555555555555}\\".into(), serial: 7, filesystem: "NTFS".into() },
        journal: Journal { id: 9, first: 0, next, lowest_valid: 0 } }
}
fn record(usn: i64) -> Record { Record { file: 0xfedcba9876543210, parent: 0xfedcba9876543211, usn, timestamp: 88, reason: 1, attributes: 0, name: OsString::from("name") } }
struct Fake { observations: VecDeque<Observation>, last: Observation, pages: VecDeque<Batch>, starts: Vec<i64> }
impl Fake {
    fn new(before: i64, after: i64, pages: Vec<Batch>) -> Self {
        Self { observations: VecDeque::from([observation(before), observation(after)]), last: observation(after), pages: pages.into(), starts: vec![] }
    }
}
impl JournalReader for Fake {
    fn observe(&mut self) -> Result<Observation, String> { Ok(self.observations.pop_front().unwrap_or_else(|| self.last.clone())) }
    fn changes(&mut self, start: i64, _: u64) -> Result<Batch, String> { self.starts.push(start); self.pages.pop_front().ok_or("No injected page".into()) }
}
fn read(fake: &mut Fake, budgets: ReadBudgets) -> Result<Interval, String> {
    read_interval(fake, &binding(&observation(0).volume), 9, 10, budgets, &Cancel::default())
}
#[test]
fn reader_keeps_every_record_beyond_fence_and_actual_endpoint_full_frn_raw_name() {
    let mut high = record(25); high.name = OsString::from_wide(&[0xd801, 65]);
    let mut fake = Fake::new(20, 70, vec![Batch { next: 30, records: vec![record(15), high] }]);
    let interval = read(&mut fake, ReadBudgets::default()).unwrap();
    assert_eq!(interval.advance.next_usn, 30); assert_eq!(interval.records.len(), 2);
    assert_eq!(interval.records[0].file, 0xfedcba9876543210);
    assert_eq!(interval.records[1].name.encode_wide().collect::<Vec<_>>(), [0xd801,65]);
    assert_eq!(fake.starts, [10]);
}
#[test]
fn reader_rejects_nonadvance_negative_out_of_range_unsorted_malformed_and_budget_without_cursor() {
    let mut malformed = record(12); malformed.name = "bad\\name".into();
    for batch in [Batch { next: 10, records: vec![] }, Batch { next: u64::MAX, records: vec![] },
        Batch { next: 30, records: vec![record(9)] }, Batch { next: 30, records: vec![record(30)] },
        Batch { next: 30, records: vec![record(20),record(12)] }, Batch { next: 30, records: vec![malformed] }] {
        assert!(read(&mut Fake::new(20,30,vec![batch]), ReadBudgets::default()).is_err());
    }
    let mut fake = Fake::new(30,40,vec![Batch { next: 20, records: vec![record(12)] },Batch { next: 40, records: vec![record(21)] }]);
    assert!(read(&mut fake, ReadBudgets { records: 1, ..ReadBudgets::default() }).is_err());
    assert_eq!(fake.starts,[10,20]);
    let mut fake = Fake::new(20,30,vec![Batch { next:30,records:vec![record(12)] }]);
    assert!(read(&mut fake, ReadBudgets { bytes:16,..ReadBudgets::default() }).is_err());
}
#[test]
fn reader_detects_postread_journal_wrap_replacement_volume_change_and_cancellation() {
    for change in 0..4 {
        let mut fake=Fake::new(20,30,vec![Batch{next:30,records:vec![record(12)]}]);
        let after=fake.observations.back_mut().unwrap();
        match change {0=>after.journal.lowest_valid=11,1=>after.journal.id=10,2=>after.volume.serial=8,_=>after.volume.guid.push('x')}
        assert!(read(&mut fake,ReadBudgets::default()).is_err());
    }
    let cancel=Cancel::default();cancel.cancel();let mut fake=Fake::new(20,30,vec![]);
    assert!(read_interval(&mut fake,&binding(&observation(0).volume),9,10,ReadBudgets::default(),&cancel).is_err());
    assert_eq!(fake.observations.len(),2);assert!(fake.starts.is_empty());
}
#[test]
fn reader_native_parser_rejects_high_v3_identity_and_unknown_version_before_planning() {
    let mut bytes=30u64.to_le_bytes().to_vec();let mut record=vec![0u8;80];
    record[0..4].copy_from_slice(&80u32.to_le_bytes());record[4..6].copy_from_slice(&3u16.to_le_bytes());
    record[8..16].copy_from_slice(&0xfedcba9876543210u64.to_le_bytes());record[24..32].copy_from_slice(&99u64.to_le_bytes());
    record[40..48].copy_from_slice(&12i64.to_le_bytes());record[56..60].copy_from_slice(&1u32.to_le_bytes());
    record[72..74].copy_from_slice(&2u16.to_le_bytes());record[74..76].copy_from_slice(&76u16.to_le_bytes());record[76..78].copy_from_slice(&65u16.to_le_bytes());
    bytes.extend(record);let page=fm_platform_windows::ntfs::parse_batch(&bytes).unwrap();assert_eq!(page.records[0].file,0xfedcba9876543210);
    let mut fake=Fake::new(20,30,vec![page]);assert_eq!(read(&mut fake,ReadBudgets::default()).unwrap().advance.next_usn,30);
    for position in [8+16,8+32] {let mut wrong=bytes.clone();wrong[position]=1;assert!(fm_platform_windows::ntfs::parse_batch(&wrong).is_err());}
    bytes[8+4..8+6].copy_from_slice(&4u16.to_le_bytes());assert!(fm_platform_windows::ntfs::parse_batch(&bytes).is_err());
}
#[test]
fn reader_private_and_inspect_authority_reject_before_factory_or_native_invocation() {
    let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"));
    let path=parent.join("r8-reader-authority");assert!(!path.exists());std::fs::create_dir(&path).unwrap();
    let private=ReadScope::private(vec![path.clone()]).unwrap();
    let crate::read_scope::ReadBinding::Private{roots,..}=private.binding() else {panic!()};
    let inspect=ReadScope::from_binding(crate::read_scope::ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();
    let calls=std::cell::Cell::new(0);
    for scope in [private,inspect] {
        assert!(with_native_authority(&scope,||{calls.set(calls.get()+1);Ok(())}).is_err());
        let entry=fm_contracts::Entry{file:roots[0].clone(),name:"r8-reader-authority".into(),is_dir:true,is_link:false,size:0,modified_ms:0,details:Default::default()};
        assert!(NativeReader::open(scope,entry).is_err());
    }
    assert_eq!(calls.get(),0);
}
