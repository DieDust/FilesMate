use super::*;
use crate::outbound;

// Readers keep a consistent snapshot across page changes and ZIP downloads.
// The desktop clones only Arc handles on each progress event.
pub(crate) struct Prepared {
    files: Vec<SharedFileItem>,
    sources: Arc<[PathBuf]>,
}

pub(super) fn collect_shared_items(inputs: &[PathBuf]) -> Result<Prepared, String> {
    let mut files = Vec::new();
    outbound::walk(inputs, true, |path, name, meta| {
        if name.len() > u16::MAX as usize {
            return Err(outbound::read_error(
                &path,
                fm_settings::localization::tr("文件路径过长"),
            ));
        }
        let download_name = name.rsplit('/').next().unwrap().to_owned();
        files.push(SharedFileItem {
            id: Uuid::new_v4().simple().to_string(),
            mime: crate::localsend::guess_mime(&download_name),
            download_name,
            name,
            path,
            size: meta.len(),
            modified: meta.modified().ok(),
        });
        Ok(())
    })?;
    Ok(Prepared {
        files,
        sources: inputs.into(),
    })
}

pub(super) struct Catalog {
    pub files: Vec<SharedFileItem>,
    pub sources: Arc<[PathBuf]>,
    pub previews: Arc<[IncomingFilePreview]>,
    pub bytes: u64,
    pub revision: String,
    pub by_id: HashMap<String, usize>,
}

impl Catalog {
    // Preparing the same selection assigns fresh temporary IDs. Compare the
    // ordered files instead so reopening the QR view won't reset every phone.
    pub fn matches(&self, next: &Prepared) -> bool {
        self.sources == next.sources
            && self.files.len() == next.files.len()
            && self.files.iter().zip(&next.files).all(|(a, b)| {
                a.path == b.path
                    && a.name == b.name
                    && a.size == b.size
                    && a.modified == b.modified
                    && a.mime == b.mime
            })
    }

    pub fn new(mut prepared: Prepared, old: Option<&Self>) -> Self {
        if let Some(old) = old {
            let previous: HashMap<_, _> = old.files.iter().map(|f| (&f.path, f)).collect();
            for item in &mut prepared.files {
                if let Some(prev) = previous.get(&item.path)
                    && prev.size == item.size
                    && prev.modified == item.modified
                {
                    item.id.clone_from(&prev.id);
                }
            }
        }
        let files = prepared.files;
        Self {
            revision: Uuid::new_v4().simple().to_string(),
            bytes: files.iter().map(|f| f.size).sum(),
            previews: files
                .iter()
                .map(|f| IncomingFilePreview {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    size: f.size,
                    mime: f.mime.clone(),
                })
                .collect(),
            by_id: files
                .iter()
                .enumerate()
                .map(|(n, f)| (f.id.clone(), n))
                .collect(),
            files,
            sources: prepared.sources,
        }
    }

    pub fn page(&self, query: &str) -> (usize, usize, bool, Vec<serde_json::Value>) {
        let param = |key| query_param(query, key).and_then(|s| s.parse::<usize>().ok());
        // An older browser tab expects an unpaged response.
        let limit = param("limit")
            .map(|n| n.clamp(1, 200))
            .unwrap_or(self.files.len().max(1));
        let pages = self.files.len().div_ceil(limit).max(1);
        let same = query_param(query, "revision").is_some_and(|s| s == self.revision);
        let page = if !same && query_param(query, "revision").is_some() {
            1
        } else {
            param("page").unwrap_or(1).clamp(1, pages)
        };
        let unchanged = same && param("knownPage") == Some(page);
        let start = (page - 1) * limit;
        let end = (start + limit).min(self.files.len());
        let items = if unchanged {
            Vec::new()
        } else {
            self.files[start..end]
                .iter()
                .map(|f| {
                    serde_json::json!({
                        "id": f.id, "name": f.name, "downloadName": f.download_name,
                        "size": f.size, "sizeLabel": format_bytes(f.size), "mime": f.mime,
                    })
                })
                .collect()
        };
        (page, pages, unchanged, items)
    }
}

impl SharedFileItem {
    pub(super) async fn open_verified(&self) -> Result<File, String> {
        let changed = || fm_settings::localization::tr("分享文件已变更，请重新添加").to_owned();
        let meta = tokio::fs::symlink_metadata(&self.path)
            .await
            .map_err(|_| changed())?;
        if !meta.is_file() || outbound::link(&meta) {
            return Err(changed());
        }
        let file = File::open(&self.path).await.map_err(|_| changed())?;
        let meta = file.metadata().await.map_err(|_| changed())?;
        if meta.len() != self.size || meta.modified().ok() != self.modified {
            return Err(changed());
        }
        Ok(file)
    }
}

#[test]
fn pages_have_no_holes_and_polls_do_not_resend_files() {
    let tmp = tempfile::tempdir().unwrap();
    for n in 0..11 {
        std::fs::write(tmp.path().join(n.to_string()), [0]).unwrap();
    }
    let items = collect_shared_items(&[tmp.path().to_path_buf()]).unwrap();
    let c = Catalog::new(items, None);
    let mut seen = HashSet::new();
    for n in 1..=3 {
        let (page, pages, unchanged, items) = c.page(&format!("page={n}&limit=5"));
        assert_eq!((page, pages, unchanged), (n, 3, false));
        for f in items {
            assert!(seen.insert(f["id"].as_str().unwrap().to_owned()));
        }
    }
    assert_eq!(seen.len(), 11);
    let (_, _, unchanged, items) = c.page(&format!(
        "page=2&limit=5&knownPage=2&revision={}",
        c.revision
    ));
    assert!(unchanged && items.is_empty());
    let (page, _, unchanged, items) = c.page("page=2&limit=5&knownPage=2&revision=stale");
    assert_eq!((page, unchanged, items.len()), (1, false, 5));
}
