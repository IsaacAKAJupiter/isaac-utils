//! Lists files to send, and saves received ones without ever replacing anything or leaving the chosen folder.

use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::connection::{Listed, shorten};

/// How much may be on its way to the disk. Without a limit, the last file would seem stuck while everything is written.
const SYNC_EVERY: u64 = 16 * 1024 * 1024;

/// Many small files go to the disk together, as waiting for each one takes long.
const SYNC_FILES: usize = 64;
const SYNC_THREADS: usize = 8;

/// Leaves room for " (2).part", as names can have 255 bytes.
const MAX_NAME: usize = 200;

/// What to send, and where it is on this device.
#[derive(Default)]
pub struct Listing {
    pub files: Vec<(Listed, PathBuf)>,
    /// All of them, so that empty ones arrive too.
    pub folders: Vec<String>,
}

impl Listing {
    /// The error is meant for the user.
    pub fn new(paths: &[PathBuf], go_on: &dyn Fn() -> bool) -> Result<Listing, String> {
        let mut listing = Listing::default();
        let mut names = HashSet::new();
        for path in paths {
            let name = top_name(path);
            let is_folder = path.is_dir();
            // Two from different places can have the same name.
            let name = (1..).map(|n| numbered(&name, n, is_folder)).find(|n| names.insert(n.clone())).unwrap();
            listing.add(path, name, &mut Vec::new(), go_on)?;
        }
        Ok(listing)
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|(f, _)| f.size).sum()
    }

    fn add(
        &mut self,
        path: &Path,
        name: String,
        inside: &mut Vec<PathBuf>,
        go_on: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        if !go_on() {
            return Err("Stopped.".into());
        }
        let failed = |e: io::Error| format!("{name} could not be read: {}", describe(&e));
        // Follows links.
        let about = path.metadata().map_err(failed)?;
        if about.is_file() {
            let (size, modified) = (about.len(), about.modified().map(millis).unwrap_or_default());
            self.files.push((Listed { path: name, size, modified }, path.into()));
        } else if about.is_dir() {
            let real = path.canonicalize().map_err(failed)?;
            if inside.contains(&real) {
                return Err(format!("{name} is a link to a folder that it's in, so it would never end."));
            }
            inside.push(real);
            self.folders.push(name.clone());
            for entry in path.read_dir().map_err(failed)? {
                let entry = entry.map_err(failed)?;
                let inner = format!("{name}/{}", entry.file_name().to_string_lossy());
                self.add(&entry.path(), inner, inside, go_on)?;
            }
            inside.pop();
        } else {
            return Err(format!("{name} isn't a normal file."));
        }
        Ok(())
    }
}

/// What to call a file or folder that the user chose.
pub fn top_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into(),
        None => "Files".into(), // Such as a whole drive.
    }
}

pub fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default()
}

/// In words that fit after a colon.
pub fn describe(e: &io::Error) -> String {
    match e.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "the disk is full.".into(),
        ErrorKind::NotFound => "it isn't there.".into(),
        ErrorKind::PermissionDenied => "this user isn't allowed to.".into(),
        ErrorKind::FileTooLarge => "the disk can't have files that big.".into(),
        _ => e.to_string(),
    }
}

/// Saves what arrives. Until it's complete, each file or folder has a name that ends with ".part".
pub struct Inbox {
    folder: PathBuf,
    /// The files and folders that were chosen, by the name they were sent with.
    chosen: BTreeMap<String, Chosen>,
    writing: Option<Writing>,
    /// Complete files that may not be on the disk yet, and how much may not be in total.
    unsynced: (Vec<File>, u64),
    pub saved: Vec<PathBuf>,
}

struct Chosen {
    is_folder: bool,
    files_left: usize,
    part: Option<PathBuf>,
}

struct Writing {
    /// The chosen file or folder that it belongs to.
    top: String,
    file: File,
    hash: Sha256,
    modified: u64,
}

fn unusable(text: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, text)
}

impl Inbox {
    pub fn new(folder: &Path, files: &[Listed], folders: &[String]) -> io::Result<Inbox> {
        let mut inbox =
            Inbox { folder: folder.into(), chosen: BTreeMap::new(), writing: None, unsynced: Default::default(), saved: Vec::new() };
        for path in folders {
            let top = path.split('/').next().unwrap_or_default();
            if !inbox.chosen.contains_key(top) {
                let part = free_name(folder, &clean(top), true, ".part", |p| std::fs::create_dir(p))?.0;
                inbox.chosen.insert(top.into(), Chosen { is_folder: true, files_left: 0, part: Some(part) });
            }
            std::fs::create_dir_all(inbox.place(path)?)?;
        }
        for Listed { path, .. } in files {
            let (top, is_folder) = match path.split_once('/') {
                Some((top, _)) => (top, true),
                None => (path.as_str(), false),
            };
            let new = || Chosen { is_folder: false, files_left: 0, part: None };
            let chosen = inbox.chosen.entry(top.into()).or_insert_with(new);
            if chosen.is_folder != is_folder || (!is_folder && chosen.files_left > 0) {
                return Err(unusable("the list of files makes no sense"));
            }
            chosen.files_left += 1;
        }
        Ok(inbox)
    }

    /// Where something in a chosen folder goes.
    fn place(&self, path: &str) -> io::Result<PathBuf> {
        let mut parts = path.split('/');
        let top = self.chosen.get(parts.next().unwrap_or_default()).and_then(|c| c.part.clone());
        let top = top.ok_or_else(|| unusable("the list of files makes no sense"))?;
        Ok(parts.fold(top, |all, part| all.join(clean(part))))
    }

    /// Begins with the next file.
    pub fn start(&mut self, listed: &Listed) -> io::Result<()> {
        let make = |p: &Path| OpenOptions::new().write(true).create_new(true).open(p);
        let (top, file) = match listed.path.rsplit_once('/') {
            Some((folder, name)) => {
                // Different names can become the same one, such as on a disk that doesn't tell a from A.
                let (_, file) = free_name(&self.place(folder)?, &clean(name), false, "", make)?;
                (listed.path.split('/').next().unwrap_or_default(), file)
            }
            None => {
                let (part, file) = free_name(&self.folder, &clean(&listed.path), false, ".part", make)?;
                if let Some(chosen) = self.chosen.get_mut(&listed.path) {
                    chosen.part = Some(part);
                }
                (listed.path.as_str(), file)
            }
        };
        let modified = listed.modified;
        self.writing = Some(Writing { top: top.into(), file, hash: Sha256::new(), modified });
        Ok(())
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let Some(now) = &mut self.writing else { return Err(unusable("there is no file")) };
        now.file.write_all(data)?;
        now.hash.update(data);
        self.unsynced.1 += data.len() as u64;
        if self.unsynced.1 >= SYNC_EVERY {
            now.file.sync_data()?;
            self.sync()?;
        }
        Ok(())
    }

    /// Returns once all complete files are on the disk.
    fn sync(&mut self) -> io::Result<()> {
        let (files, _) = std::mem::take(&mut self.unsynced);
        std::thread::scope(|threads| {
            let sync = |some: &[File]| some.iter().try_for_each(File::sync_all);
            let all: Vec<_> = files
                .chunks(files.len().div_ceil(SYNC_THREADS).max(1))
                .map(|some| threads.spawn(move || sync(some)))
                .collect();
            all.into_iter().try_for_each(|t| t.join().unwrap_or_else(|_| Err(io::Error::other("it could not be saved"))))
        })
    }

    /// Returns false if it isn't what was sent.
    pub fn finish(&mut self, hash: &str) -> io::Result<bool> {
        let Some(now) = self.writing.take() else { return Err(unusable("there is no file")) };
        if hex::encode(now.hash.finalize()) != hash {
            return Ok(false);
        }
        // Not every disk can keep the date, and it isn't worth failing for.
        if now.modified > 0 {
            let _ = now.file.set_modified(UNIX_EPOCH + Duration::from_millis(now.modified.min(1 << 50)));
        }
        self.unsynced.0.push(now.file);
        let done = self.chosen.get_mut(&now.top).is_some_and(|chosen| {
            chosen.files_left = chosen.files_left.saturating_sub(1);
            chosen.files_left == 0
        });
        if done || self.unsynced.0.len() >= SYNC_FILES {
            self.sync()?;
        }
        if done {
            self.reveal(&now.top)?;
        }
        Ok(true)
    }

    /// Once all files are there. Folders without any are still left.
    pub fn close(&mut self) -> io::Result<()> {
        let left: Vec<_> = self.chosen.iter().filter(|(_, c)| c.part.is_some()).map(|(top, _)| top.clone()).collect();
        left.iter().try_for_each(|top| self.reveal(top))
    }

    /// Gives a complete file or folder its real name.
    fn reveal(&mut self, top: &str) -> io::Result<()> {
        let Some(chosen) = self.chosen.get_mut(top) else { return Ok(()) };
        let Some(part) = &chosen.part else { return Ok(()) };
        let (path, _) = free_name(&self.folder, &clean(top), chosen.is_folder, "", |path| {
            if chosen.is_folder {
                return rename(part, path);
            }
            // Takes the name first, as renaming would replace what's there.
            OpenOptions::new().write(true).create_new(true).open(path)?;
            rename(part, path).inspect_err(|_| drop(std::fs::remove_file(path)))
        })?;
        chosen.part = None;
        self.saved.push(path);
        Ok(())
    }
}

/// Removes what isn't complete.
impl Drop for Inbox {
    fn drop(&mut self) {
        // Open files can't be removed on Windows.
        (self.writing, self.unsynced) = Default::default();
        for Chosen { is_folder, part, .. } in self.chosen.values() {
            let Some(part) = part else { continue };
            let removed = if *is_folder { std::fs::remove_dir_all(part) } else { std::fs::remove_file(part) };
            if let Err(e) = removed {
                eprintln!("link: could not remove {}: {e}", part.display());
            }
        }
    }
}

/// Tries for a moment, as a virus scanner may still be looking at it.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let since = Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == ErrorKind::PermissionDenied && since.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

/// Makes something with the first name that isn't taken yet: "name", "name (2)" and so on.
fn free_name<T>(
    folder: &Path,
    name: &str,
    is_folder: bool,
    ending: &str,
    make: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    for n in 1..10_000 {
        let path = folder.join(numbered(name, n, is_folder) + ending);
        if path.symlink_metadata().is_ok() {
            continue;
        }
        match make(&path) {
            Ok(made) => return Ok((path, made)),
            Err(e) if matches!(e.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty) => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, "there are too many with that name"))
}

fn numbered(name: &str, n: usize, is_folder: bool) -> String {
    match name.rsplit_once('.') {
        _ if n == 1 => name.into(),
        Some((stem, ending)) if !is_folder && !stem.is_empty() => format!("{stem} ({n}).{ending}"),
        _ => format!("{name} ({n})"),
    }
}

/// A name from another device, made safe and usable here. It can't lead to another folder.
fn clean(name: &str) -> String {
    let options = sanitize_filename::Options { windows: cfg!(windows), truncate: false, replacement: "_" };
    let name = sanitize_filename::sanitize_with_options(name, options);
    let name = match name.rsplit_once('.') {
        _ if name.len() <= MAX_NAME => name,
        Some((stem, ending)) if ending.len() < 20 => format!("{}.{ending}", shorten(stem, MAX_NAME - 20)),
        _ => shorten(&name, MAX_NAME).into(),
    };
    if name.is_empty() || name.chars().all(|c| c == '.') { "_".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::random;

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("link-files-{}", hex::encode(random::<8>())));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn listed(path: &str) -> Listed {
        Listed { path: path.into(), size: 2, modified: 1_000_000_000_000 }
    }

    fn save(inbox: &mut Inbox, listed: &Listed) {
        inbox.start(listed).unwrap();
        inbox.write(b"hi").unwrap();
        assert!(inbox.finish(&hex::encode(Sha256::digest(b"hi"))).unwrap());
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            folder.read_dir().unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn never_replaces_anything() {
        let to = folder();
        std::fs::write(to.join("a.txt"), "old").unwrap();
        std::fs::create_dir(to.join("v1.2")).unwrap();
        let files = [listed("a.txt"), listed("v1.2/inner/b"), listed("v1.2/inner/c")];
        let mut inbox = Inbox::new(&to, &files, &["v1.2".into(), "v1.2/inner".into(), "empty".into()]).unwrap();
        files.iter().for_each(|f| save(&mut inbox, f));
        inbox.close().unwrap();
        assert_eq!(inbox.saved.len(), 3);
        drop(inbox);
        assert_eq!(names(&to), ["a (2).txt", "a.txt", "empty", "v1.2", "v1.2 (2)"]);
        assert_eq!(std::fs::read(to.join("a.txt")).unwrap(), b"old");
        assert_eq!(names(&to.join("v1.2 (2)/inner")), ["b", "c"]);
        let modified = to.join("a (2).txt").metadata().unwrap().modified().unwrap();
        assert_eq!(millis(modified), 1_000_000_000_000);
        std::fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn removes_what_is_not_complete() {
        let to = folder();
        let files = [listed("done"), listed("damaged"), listed("folder/one"), listed("folder/two")];
        let mut inbox = Inbox::new(&to, &files, &["folder".into()]).unwrap();
        save(&mut inbox, &files[0]);
        save(&mut inbox, &files[2]);
        inbox.start(&files[1]).unwrap();
        assert_eq!(names(&to), ["damaged.part", "done", "folder.part"]);
        assert!(!inbox.finish("something else").unwrap());
        drop(inbox);
        assert_eq!(names(&to), ["done"]);
        std::fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn stays_in_its_folder() {
        let outside = folder();
        let to = outside.join("to");
        std::fs::create_dir(&to).unwrap();
        for path in ["..", "/", "", "../up", "a/../../up", "/etc/x", "C:\\x", "C:/x", "a//b", "./x", "..\\up"] {
            let folders: Vec<_> = path.rsplit_once('/').map(|(f, _)| f.into()).into_iter().collect();
            let Ok(mut inbox) = Inbox::new(&to, &[listed(path)], &folders) else { continue };
            save(&mut inbox, &listed(path));
            inbox.close().unwrap();
        }
        assert_eq!(names(&outside), ["to"]);
        // Inside of a folder that wasn't listed, or both a file and a folder.
        assert!(Inbox::new(&to, &[listed("x/y")], &[]).is_err());
        assert!(Inbox::new(&to, &[listed("x")], &["x".into()]).is_err());
        assert!(Inbox::new(&to, &[listed("x"), listed("x")], &[]).is_err());
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn names_fit() {
        assert!(clean(&"é".repeat(200)).len() <= MAX_NAME);
        assert!(clean(&format!("{}.jpeg", "x".repeat(300))).ends_with("x.jpeg"));
        assert_eq!(numbered(".bashrc", 2, false), ".bashrc (2)");
        assert_eq!(clean(".bashrc"), ".bashrc");
    }

    #[test]
    fn lists_folders() {
        let from = folder();
        std::fs::create_dir_all(from.join("x/Photos/empty")).unwrap();
        std::fs::create_dir_all(from.join("y/Photos")).unwrap();
        std::fs::write(from.join("x/Photos/1.jpg"), "12345").unwrap();
        let listing = Listing::new(&[from.join("x/Photos"), from.join("y/Photos")], &|| true).unwrap();
        assert_eq!(listing.files[0].0.path, "Photos/1.jpg");
        assert_eq!((listing.files.len(), listing.size()), (1, 5));
        assert_eq!(listing.folders, ["Photos", "Photos/empty", "Photos (2)"]);
        let missing = Listing::new(&[from.join("gone.txt")], &|| true).err().unwrap();
        assert_eq!(missing, "gone.txt could not be read: it isn't there.");
        std::fs::remove_dir_all(from).unwrap();
    }
}
