use std::{collections::BTreeMap, fs, path::PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Args as ParseArgs;
use serde_json::json;

use crate::{files, repo};

#[derive(ParseArgs)]
#[group(required = true, multiple = false)]
pub(crate) struct IconArgs {
    #[arg(long)]
    check: bool,
    #[arg(long)]
    output_dir: Option<PathBuf>,
}

pub(crate) fn icons(args: IconArgs) -> Result<()> {
    use std::fmt::Write;
    let root = repo().join("crates/desktop/assets/kubai-tag-icons");
    let index_source = fs::read_to_string(root.join("line.tsv"))?;
    let mut catalog = BTreeMap::new();
    for row in index_source.lines() {
        let columns: Vec<_> = row.splitn(4, '\t').collect();
        let [name, _, _, keywords] = columns[..] else {
            anyhow::bail!("Invalid tag icon index row")
        };
        let valid = name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
        ensure!(
            valid && catalog.insert(name, keywords).is_none(),
            "Invalid or duplicate icon name: {name:?}"
        );
    }
    let files = fs::read_dir(root.join("svg"))?.collect::<std::io::Result<Vec<_>>>()?;
    let files: BTreeMap<_, _> = files
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "svg") && p.is_file())
        .map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), p))
        .collect();
    let missing: Vec<_> = catalog
        .keys()
        .filter(|name| !files.contains_key(**name))
        .collect();
    let extra: Vec<_> = files
        .keys()
        .filter(|name| !catalog.contains_key(name.as_str()))
        .collect();
    ensure!(
        missing.is_empty() && extra.is_empty(),
        "SVG files and catalog differ. Missing {missing:?}. Extra {extra:?}."
    );

    let mut packed = Vec::new();
    let mut index = String::new();
    for (name, keywords) in &catalog {
        let image = files::read(&files[*name])?;
        let document = roxmltree::Document::parse(std::str::from_utf8(&image)?)
            .with_context(|| format!("Parsing {name}.svg"))?;
        let tag = document.root_element().tag_name();
        ensure!(
            tag.name() == "svg" && tag.namespace() == Some("http://www.w3.org/2000/svg"),
            "Expected an SVG document in {name}.svg"
        );
        writeln!(
            index,
            "{name}\t{}\t{}\t{keywords}",
            packed.len(),
            image.len()
        )?;
        packed.extend(image);
    }
    let generated = [
        ("line.svgpack", packed.as_slice()),
        ("line.tsv", index.as_bytes()),
    ];
    if let Some(output) = args.output_dir {
        fs::create_dir_all(&output)?;
        for (name, bytes) in generated {
            fs::write(output.join(name), bytes)?;
        }
        println!(
            "Wrote {} icons and their index to {}",
            catalog.len(),
            output.display()
        );
    } else {
        for (name, bytes) in generated {
            ensure!(
                files::read(&root.join(name))? == bytes,
                "Generated {name} differs"
            );
        }
        println!(
            "Verified {} SVGs against line.svgpack and line.tsv.",
            catalog.len()
        );
    }
    Ok(())
}

#[derive(ParseArgs)]
pub(crate) struct CloudArgs {
    output: PathBuf,
}

pub(crate) fn cloud_boundary(args: CloudArgs) -> Result<()> {
    let output = files::output(&args.output)?;
    let desktop = repo().join("crates/desktop");
    let source_path = desktop.join("src/workspace_policy/cloud.rs");
    let application_path = repo().join("crates/application/src/cloud_locations.rs");
    let source = fs::read_to_string(&source_path)?;
    let application = fs::read_to_string(&application_path)?;
    let index = source
        .find("#[derive(Default)]")
        .context("Missing cloud desktop adapter")?;
    let methods = &source[index..];
    let desktop_slice = methods
        .split_once("    fn cloud_add_button(")
        .context("Missing cloud rendering boundary")?
        .0;
    let catalog = application
        .split_once("#[cfg(test)]")
        .context("Missing cloud catalog test boundary")?
        .0;
    let fixtures = desktop.join("tests/cloud_mode");
    let adapter = fs::read_to_string(fixtures.join("adapter.rs"))?;
    let cases = fs::read_to_string(fixtures.join("cases.rs"))?;
    let backend = fs::read_to_string(fixtures.join("backend.rs"))?;
    let text = format!(
        "#![allow(dead_code,unused_imports)]\n{adapter}\nmod catalog {{\n{catalog}{backend}\n}}\nuse catalog::{{Catalog,Owner,Published}};\nmod cloud_message {{pub(super) fn display(s:&str)->String{{s.into()}}}}\n{desktop_slice}}}\n\n{cases}"
    );
    let current = repo().join("installer/tools/src/dev.rs");
    let bound = [
        source_path.clone(),
        application_path.clone(),
        current,
        fixtures.join("adapter.rs"),
        fixtures.join("cases.rs"),
        fixtures.join("backend.rs"),
    ];
    let inputs = bound
        .iter()
        .map(|path| {
            Ok(json!({"path": path, "bytes": path.metadata()?.len(), "sha256": files::sha(path)?}))
        })
        .collect::<Result<Vec<_>>>()?;
    let generated_sha = files::sha_bytes(text.as_bytes());
    let emitted = output.join("boundary.rs");
    fs::create_dir(&output).with_context(|| format!("Creating {}", output.display()))?;
    fs::write(&emitted, text)?;
    files::write_json(
        &output.join("BOUNDARY.json"),
        &json!({
            "source": source_path, "source_sha256": files::sha_bytes(source.as_bytes()),
            "application": application_path, "application_sha256": files::sha_bytes(application.as_bytes()),
            "desktop_slice_sha256": files::sha_bytes(desktop_slice.as_bytes()),
            "catalog_slice_sha256": files::sha_bytes(catalog.as_bytes()), "generated_sha256": generated_sha,
            "adapter_sha256": files::sha_bytes(adapter.as_bytes()), "cases_sha256": files::sha_bytes(cases.as_bytes()),
            "limitations": ["GPUI Context/Entity/Task/prompt adapters are inert; not full Browser or GUI",
                "Native Backend replaced by finite in-memory spy; actual Catalog scheduling/thread/cancellation/publishing unchanged",
                "UI-only cloud_message projection inert; not localization tests"], "bound_files": inputs,
        }),
    )?;
    println!(
        "{}",
        json!({"emitted": emitted, "generated_sha256": generated_sha,
        "actual_desktop_methods": true, "actual_catalog": true, "native_io": false})
    );
    Ok(())
}
