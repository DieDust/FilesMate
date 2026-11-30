#[cfg(windows)]
fn main() {
    if let Err(error) = run() {
        eprintln!("FilesMate filename index: {error}");
        std::process::exit(2);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("FilesMate filename indexing is available on Windows");
    std::process::exit(2);
}

#[cfg(windows)]
fn run() -> fm_index::native_filename_index::Result<()> {
    use fm_index::native_filename_index::{
        FollowVolume, Snapshot, build_corpus, build_directory, build_volume,
    };
    use std::{
        env,
        fs::File,
        io::{self, BufRead, BufReader, Write},
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    const HELP: &str = "FilesMate experimental filename index\n\n\
  build-volume <drive-root> <new-index-dir>\n\
  build-directory <folder> <new-index-dir>\n\
  build-corpus <utf8-filename-list> <new-index-dir>\n\
  sync <index-dir>\n\
  watch <index-dir>\n\
  info <index-dir>\n\
  query <index-dir> [filename-substring]\n\n\
Volume commands use the current process's NTFS read access. Query without a\n\
substring accepts UTF-8 lines on stdin and returns one JSON result per line.";

    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let command = args.first().and_then(|arg| arg.to_str());
    match (command, args.as_slice()) {
        (None | Some("--help" | "-h"), _) => println!("{HELP}"),
        (Some("build-volume"), [_, root, output]) => {
            println!(
                "{}",
                serde_json::to_string(&build_volume(Path::new(root), Path::new(output))?)?
            );
        }
        (Some("build-directory"), [_, root, output]) => {
            println!(
                "{}",
                serde_json::to_string(&build_directory(Path::new(root), Path::new(output))?)?
            );
        }
        (Some("build-corpus"), [_, list, output]) => {
            let input = BufReader::new(File::open(list)?);
            println!(
                "{}",
                serde_json::to_string(&build_corpus(input, Path::new(output))?)?
            );
        }
        (Some("info"), [_, directory]) => {
            println!(
                "{}",
                serde_json::to_string(&Snapshot::open(Path::new(directory))?.info()?)?
            );
        }
        (Some("sync" | "watch"), [_, directory]) => {
            let mut volume = FollowVolume::open(Path::new(directory))?;
            let watch = command == Some("watch");
            loop {
                let report = volume.sync()?;
                if !watch || report.changed != 0 || report.rebuilt {
                    println!("{}", serde_json::to_string(&report)?);
                }
                if !watch {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
        (Some("query"), [_, directory] | [_, directory, _]) => {
            let snapshot = Snapshot::open(Path::new(directory))?;
            let mut stdout = io::stdout().lock();
            let mut query = |text: &str| -> fm_index::native_filename_index::Result<()> {
                let started = Instant::now();
                let hits = snapshot.search(text, 50)?;
                let elapsed_us = started.elapsed().as_secs_f64() * 1_000_000.0;
                let hits = hits.iter().map(|hit| serde_json::json!({
                    "name": hit.name.to_string_lossy(), "path": hit.path.to_string_lossy(), "directory": hit.is_dir
                })).collect::<Vec<_>>();
                serde_json::to_writer(
                    &mut stdout,
                    &serde_json::json!({"elapsed_us": elapsed_us, "hits": hits}),
                )?;
                writeln!(stdout)?;
                stdout.flush()?;
                Ok(())
            };
            if let Some(keyword) = args.get(2) {
                query(keyword.to_str().ok_or("The query must be Unicode")?)?;
            } else {
                for line in io::stdin().lock().lines() {
                    query(&line?)?;
                }
            }
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}
