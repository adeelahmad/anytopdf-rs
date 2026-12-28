//! Source order, folder sections and per-folder output for directory inputs.
use anytopdf_core::DocumentGraph;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// How files found in a directory are ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub(crate) enum SortKey {
    /// Full path, so files and subfolders interleave by name (the original order).
    #[default]
    Path,
    /// File name, numbers compared by value (2 before 10); each folder's files come
    /// before its subfolders.
    Name,
    /// Last modified time, oldest first.
    Modified,
    /// Creation time, oldest first (modified time where the system has none).
    Created,
    /// File size, smallest first.
    Size,
    /// File extension, then name.
    Type,
}

impl std::str::FromStr for SortKey {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        <Self as clap::ValueEnum>::from_str(s, true)
    }
}

/// The command-line input that `path` was found under: its index and its canonical path.
fn root_of<'a>(path: &Path, roots: &'a [PathBuf]) -> Option<(usize, &'a Path)> {
    roots
        .iter()
        .enumerate()
        .find(|(_, r)| path.starts_with(r))
        .map(|(i, r)| (i, r.as_path()))
}

/// Folder names between `root` and the file, outermost first.
fn folders(path: &Path, root: &Path) -> Vec<String> {
    let Ok(rel) = path.strip_prefix(root) else {
        return Vec::new();
    };
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    parts.pop();
    parts
}

#[derive(Clone, Copy)]
struct Facts {
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    size: u64,
}

fn facts(path: &Path) -> Facts {
    let meta = std::fs::metadata(path).ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok());
    Facts {
        modified,
        created: meta.as_ref().and_then(|m| m.created().ok()).or(modified),
        size: meta.map_or(0, |m| m.len()),
    }
}

/// Compare text with digit runs compared by value and letters case-insensitively.
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(d) = it.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(d);
                        it.next();
                    }
                    digits
                };
                let (da, db) = (take(&mut a), take(&mut b));
                let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let order = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Order discovered inputs: grouped by the command-line input they came from (in
/// command-line order), then by `key` inside each folder. For every key but `path`, a
/// folder's own files come before its subfolders and subfolders are in name order.
/// `reverse` flips the key and the subfolder order.
pub(crate) fn order_inputs(
    mut inputs: Vec<PathBuf>,
    roots: &[PathBuf],
    key: SortKey,
    reverse: bool,
) -> Vec<PathBuf> {
    let flip = |o: Ordering| if reverse { o.reverse() } else { o };
    let root_index = |p: &Path| root_of(p, roots).map_or(usize::MAX, |(i, _)| i);
    if key == SortKey::Path {
        inputs.sort_by(|a, b| {
            root_index(a)
                .cmp(&root_index(b))
                .then_with(|| flip(a.cmp(b)))
        });
        return inputs;
    }
    let facts: HashMap<PathBuf, Facts> = inputs.iter().map(|p| (p.clone(), facts(p))).collect();
    let folders_of = |p: &Path| root_of(p, roots).map_or_else(Vec::new, |(_, r)| folders(p, r));
    let by_key = |a: &Path, b: &Path| -> Ordering {
        let (fa, fb) = (facts[a], facts[b]);
        let name = || natural_cmp(&file_name(a), &file_name(b));
        let order = match key {
            SortKey::Path | SortKey::Name => name(),
            SortKey::Modified => fa.modified.cmp(&fb.modified),
            SortKey::Created => fa.created.cmp(&fb.created),
            SortKey::Size => fa.size.cmp(&fb.size),
            SortKey::Type => extension(a).cmp(&extension(b)),
        };
        flip(order.then_with(name)).then_with(|| a.cmp(b))
    };
    inputs.sort_by(|a, b| {
        root_index(a).cmp(&root_index(b)).then_with(|| {
            let (da, db) = (folders_of(a), folders_of(b));
            for (x, y) in da.iter().zip(&db) {
                if x != y {
                    return flip(natural_cmp(x, y)).then_with(|| x.cmp(y));
                }
            }
            // Same folder, or one folder holds the other: its own files come first.
            da.len().cmp(&db.len()).then_with(|| by_key(a, b))
        })
    });
    inputs
}

/// Output grouping for `--split-top-dirs`: the name of the PDF a file goes into.
/// Files directly in a directory input go into a PDF named after that directory, files
/// in one of its subfolders into a PDF named after the subfolder; a file named on the
/// command line gets a PDF of its own.
pub(crate) fn top_dir_group(path: &Path, roots: &[PathBuf]) -> String {
    let stem = |p: &Path| {
        p.file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    match root_of(path, roots) {
        Some((_, root)) if root != path => match folders(path, root).first() {
            Some(top) => top.clone(),
            None => file_name(root),
        },
        _ => stem(path),
    }
}

/// Record each source's folders below its directory input as `outline.folders`, so
/// bookmarks and the table of contents show one section per folder. With several
/// inputs the directory's own name is the outermost section; with `split` the
/// top-level folder is dropped, since it names the PDF. Sources that already carry
/// folders (bookmark lists) keep theirs.
pub(crate) fn label_folders(graph: &mut DocumentGraph, roots: &[PathBuf], split: bool) {
    for source in &mut graph.sources {
        if source.metadata.contains_key("outline.folders") {
            continue;
        }
        let path = source
            .path
            .canonicalize()
            .unwrap_or_else(|_| source.path.clone());
        let Some((_, root)) = root_of(&path, roots) else {
            continue;
        };
        if root == path {
            continue;
        }
        let mut parts = folders(&path, root);
        if split {
            if !parts.is_empty() {
                parts.remove(0);
            }
        } else if roots.len() > 1 {
            parts.insert(0, file_name(root));
        }
        if !parts.is_empty() {
            source
                .metadata
                .insert("outline.folders".into(), parts.join("\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn names(paths: &[PathBuf], root: &Path) -> Vec<String> {
        paths
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    fn tree() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("a/b")).unwrap();
        let files = ["z.txt", "10.png", "2.png", "a/notes.md", "a/b/c.txt"];
        for (i, f) in files.iter().enumerate() {
            fs::write(root.join(f), "x".repeat(10 - i)).unwrap();
        }
        let mut inputs: Vec<PathBuf> = files.iter().map(|f| root.join(f)).collect();
        inputs.sort();
        (dir, root, inputs)
    }

    #[test]
    fn path_order_keeps_the_original_interleaving() {
        let (_d, root, inputs) = tree();
        let out = order_inputs(inputs, std::slice::from_ref(&root), SortKey::Path, false);
        assert_eq!(
            names(&out, &root),
            ["10.png", "2.png", "a/b/c.txt", "a/notes.md", "z.txt"]
        );
    }

    #[test]
    fn name_order_is_natural_with_files_before_subfolders() {
        let (_d, root, inputs) = tree();
        let roots = std::slice::from_ref(&root);
        let out = order_inputs(inputs.clone(), roots, SortKey::Name, false);
        assert_eq!(
            names(&out, &root),
            ["2.png", "10.png", "z.txt", "a/notes.md", "a/b/c.txt"]
        );
        let out = order_inputs(inputs, roots, SortKey::Name, true);
        assert_eq!(
            names(&out, &root),
            ["z.txt", "10.png", "2.png", "a/notes.md", "a/b/c.txt"]
        );
    }

    #[test]
    fn size_order_sorts_inside_each_folder() {
        let (_d, root, inputs) = tree();
        let out = order_inputs(inputs, std::slice::from_ref(&root), SortKey::Size, false);
        // Sizes: z.txt 10, 10.png 9, 2.png 8.
        assert_eq!(
            names(&out, &root),
            ["2.png", "10.png", "z.txt", "a/notes.md", "a/b/c.txt"]
        );
    }

    #[test]
    fn modified_order_follows_file_times() {
        let (_d, root, inputs) = tree();
        let at = |secs| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        for (f, t) in [("z.txt", 1), ("10.png", 3), ("2.png", 2)] {
            fs::File::options()
                .write(true)
                .open(root.join(f))
                .unwrap()
                .set_modified(at(t))
                .unwrap();
        }
        let out = order_inputs(
            inputs,
            std::slice::from_ref(&root),
            SortKey::Modified,
            false,
        );
        assert_eq!(&names(&out, &root)[..3], ["z.txt", "2.png", "10.png"]);
    }

    #[test]
    fn natural_compare_orders_numbers_by_value() {
        assert_eq!(natural_cmp("page2", "page10"), Ordering::Less);
        assert_eq!(natural_cmp("Page02", "page2"), Ordering::Equal);
        assert_eq!(natural_cmp("b", "A"), Ordering::Greater);
    }

    #[test]
    fn groups_and_folders_follow_the_directory_input() {
        let root = PathBuf::from("/in/docs");
        let roots = [root.clone(), PathBuf::from("/in/single.txt")];
        assert_eq!(top_dir_group(&root.join("loose.txt"), &roots), "docs");
        assert_eq!(top_dir_group(&root.join("alice/x/y.pdf"), &roots), "alice");
        assert_eq!(top_dir_group(Path::new("/in/single.txt"), &roots), "single");
        assert_eq!(folders(&root.join("alice/x/y.pdf"), &root), ["alice", "x"]);
    }
}
