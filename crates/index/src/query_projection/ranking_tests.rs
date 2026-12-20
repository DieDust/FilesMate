use super::*;
use fm_contracts::{SearchResultType as Kind, SearchUsageScore};
fn score(id: u64, opens: u32) -> SearchUsageScore { SearchUsageScore {file: FileId {volume: 1, object: id}, opens} }

#[test]
fn frequency_cannot_cross_relevance_or_inject_nonmatching_files_and_disable_restores_base() {
    let db = db();
    for (id, name) in [(1,"QQ.exe"),(2,"QQ.lnk"),(3,"QQ helper.exe"),(4,"myQQ.txt"),(5,"mail.exe")] {
        add(&db,id,r"E:\samples",name,false,10,Default::default());
    }
    let q = SearchQuery {text: "qq".into(), ..Default::default()};
    let mut f = SearchFeatures::default();
    let base = project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f);
    f.ranking.smart_enabled = true;
    f.usage = vec![score(2,3),score(3,100),score(4,200),score(5,9999)];
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![2,1,3,4]);
    f.ranking.smart_enabled = false;
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),base);
    f.ranking.smart_enabled = true; f.usage.clear();
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![1,2,3,4]);
}

#[test]
fn explicit_type_priority_precedes_grouping_and_smart_ranking_breaks_ties_within_type() {
    let db = db();
    for (id,name,dir) in [(1,"QQ.exe",false),(2,"QQ.lnk",false),(3,"QQ.txt",false),
        (4,"QQ",true),(5,"QQ helper.exe",false)] {add(&db,id,r"E:\samples",name,dir,1,Default::default());}
    let q = SearchQuery {text:"qq".into(), ..Default::default()};
    let mut f=SearchFeatures::default();
    // No type or relevance buckets when the user selects the name column.
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![4,5,1,2,3]);
    f.ranking.smart_enabled=true;
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![4,1,2,3,5]);
    // Explicit types have the same precedence as the native index. Exact
    // matches still outrank prefixes within the application group.
    f.ranking.type_priority=vec![Kind::Application,Kind::Shortcut,Kind::Document,Kind::Folder];
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![1,5,2,3,4]);
    f.ranking.type_priority=vec![Kind::Document,Kind::Shortcut];
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![3,2,4,1,5]);
}

#[test]
fn explicit_extensions_override_their_category_before_results_are_paged() {
    use fm_contracts::{CustomFileExtension, SearchExtensionPriority};
    let db = db();
    for (id, name, is_dir) in [
        (1, "sample.txt", false), (2, "z sample.YAML", false),
        (3, "sample.yaml", true), (4, "sample.pdf", false),
    ] {
        add(&db, id, r"E:\samples", name, is_dir, 1, Default::default());
    }
    let q = SearchQuery { text: "sample".into(), ..Default::default() };
    let mut features = SearchFeatures::default();
    features.ranking.smart_enabled = true;
    features.ranking.type_priority = vec![Kind::Document, Kind::Folder, Kind::Other];
    features.ranking.extension_priority = vec![
        SearchExtensionPriority { extension: CustomFileExtension::parse(".yaml").unwrap(), before_type: 0 },
        SearchExtensionPriority { extension: CustomFileExtension::parse(".pdf").unwrap(), before_type: 2 },
    ];
    assert_eq!(project(&db, &q, Scope::Global, &all(), SearchSort::default(), &features), [2, 1, 3, 4]);
    let first: u64 = db.query_row("SELECT id FROM results ORDER BY ordinal LIMIT 1", [], |r| r.get(0)).unwrap();
    assert_eq!(first, 2);
}

#[test]
fn secondary_direction_nulls_natural_ties_and_page_boundaries_are_stable() {
    let db=db();
    for (id,name,size,created) in [(1,"item10.txt",4,Some(10)),(2,"item2.txt",4,Some(20)),
        (3,"item1.txt",4,None),(4,"item3.txt",9,Some(1))] {
        add(&db,id,r"E:\samples",name,false,size,EntryDetails {created_ms:created,..Default::default()});
    }
    let q=SearchQuery {text:"item".into(),..Default::default()};
    let mut f=SearchFeatures::default();
    f.ranking.secondary_sort=Some("created".into()); f.ranking.secondary_descending=true;
    let sort=SearchSort {column:SortColumn::Size,descending:false};
    assert_eq!(project(&db,&q,Scope::Global,&all(),sort,&f),vec![2,1,3,4]);
    for _ in 0..3 {
        let ids=project(&db,&q,Scope::Global,&all(),sort,&f);
        let mut pages=vec![];
        for offset in [0,2] {
            pages.extend(db.prepare("SELECT id FROM results ORDER BY ordinal LIMIT 2 OFFSET ?")
                .unwrap().query_map([offset],|r|r.get::<_,u64>(0)).unwrap().map(Result::unwrap));
        }
        assert_eq!(ids,pages);
    }
    f.ranking.secondary_sort=Some("name".into()); f.ranking.secondary_descending=false;
    assert_eq!(project(&db,&q,Scope::Global,&all(),sort,&f),vec![3,2,1,4]);
}

#[test]
fn every_supported_primary_secondary_direction_executes_before_paging() {
    let db=db();
    add(&db,1,r"E:\samples","file2.txt",false,1,Default::default());
    add(&db,2,r"E:\samples","file10.txt",false,2,Default::default());
    for primary in SortColumn::AVAILABLE { for secondary in SortColumn::AVAILABLE {
        for descending in [false,true] { for secondary_descending in [false,true] {
            let mut f=SearchFeatures::default();
            f.ranking.secondary_sort=Some(secondary.id().into());f.ranking.secondary_descending=secondary_descending;
            assert_eq!(project(&db,&SearchQuery::default(),Scope::Global,&all(),SearchSort {column:primary,descending},&f).len(),2);
        }}
    }}
}

#[test]
fn path_only_match_and_quotes_are_bound_and_complex_queries_ignore_frequency() {
    let db=db();
    add(&db,1,r"E:\samples\QQ","mail.txt",false,1,Default::default());
    add(&db,2,r"E:\samples","QQ.exe",false,1,Default::default());
    let mut f=SearchFeatures::default(); f.ranking.smart_enabled=true;
    f.usage=vec![score(1,999)];
    let mut q=SearchQuery {text:"qq".into(),flags:Flags {match_path:true,..Default::default()},..Default::default()};
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![2,1]);
    q.text=".*".into();q.flags.regex=true;
    let boosted=project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f);
    f.usage.clear();
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),boosted);
    q.flags=Flags::default();q.text="x'qq".into();
    add(&db,3,r"E:\samples","x'qq.exe",false,1,Default::default());
    assert_eq!(project(&db,&q,Scope::Global,&all(),SearchSort::default(),&f),vec![3]);
}
