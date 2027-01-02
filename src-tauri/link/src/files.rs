//! Lists files to send, and saves received ones without ever replacing anything or leaving the chosen folder.

use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::connection::{Listed, shorten};
use crate::system::create_private;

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
            // Always in the same order, so that a transfer can carry on later.
            let mut entries =
                path.read_dir().and_then(|all| all.collect::<io::Result<Vec<_>>>()).map_err(failed)?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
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

/// What another device sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub files: Vec<Listed>,
    pub folders: Vec<String>,
    /// For the clipboard.
    #[serde(default)]
    pub picture: bool,
}

impl Offer {
    pub fn size(&self) -> u64 {
        self.files.iter().fold(0, |all, f| all.saturating_add(f.size))
    }
}

/// What is known about a transfer that stopped halfway, each on its own line of a file. Only ever added to, as there can
/// be many thousands of files.
#[derive(Serialize, Deserialize)]
enum Note {
    Begin { about: About, offer: Offer, folder: PathBuf },
    /// A chosen folder is being saved there.
    Folder { top: String, part: PathBuf },
    /// The file with that number is being saved there.
    File { number: usize, path: PathBuf },
    /// So many files are complete and on the disk.
    Done { files: usize },
    /// A chosen file or folder has its real name now.
    Saved { top: String, path: PathBuf },
}

/// For showing it again after a restart.
#[derive(Clone, Serialize, Deserialize)]
pub struct About {
    pub name: String,
    pub at: u64,
}

/// Where the notes go. Without them it still works, but can't carry on later.
struct Notes(PathBuf, Option<File>);

impl Notes {
    fn add(&mut self, note: &Note) {
        let Some(file) = &mut self.1 else { return };
        let line = serde_json::to_vec(note).map_err(io::Error::from).and_then(|mut line| {
            line.push(b'\n');
            file.write_all(&line)
        });
        if let Err(e) = line {
            eprintln!("link: could not keep notes: {e}");
            self.remove();
        }
    }

    fn remove(&mut self) {
        // Open files can't be removed on Windows.
        if self.1.take().is_some() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Saves what arrives. Until it's complete, each file or folder has a name that ends with ".part".
pub struct Inbox {
    folder: PathBuf,
    /// The files and folders that were chosen, by the name they were sent with.
    chosen: BTreeMap<String, Chosen>,
    writing: Option<Writing>,
    notes: Notes,
    /// How many files are complete.
    complete: usize,
    /// The file that was being written when it stopped.
    partial: Option<PathBuf>,
    keep: bool,
    /// Complete files that may not be on the disk yet, and how much may not be in total.
    unsynced: (Vec<File>, u64),
    pub saved: Vec<PathBuf>,
}

#[derive(Debug)]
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
    /// `notes` is the file to remember in how far it got.
    pub fn new(folder: &Path, offer: &Offer, about: About, notes: &Path) -> io::Result<Inbox> {
        let mut inbox = Inbox::empty(folder, notes);
        let file = notes.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| create_private(notes));
        inbox.notes.1 = file.inspect_err(|e| eprintln!("link: could not keep notes: {e}")).ok();
        inbox.notes.add(&Note::Begin { about, offer: offer.clone(), folder: folder.into() });
        inbox.expect(offer)?;
        for path in &offer.folders {
            let top = path.split('/').next().unwrap_or_default();
            if let Some(chosen) = inbox.chosen.get_mut(top)
                && chosen.part.is_none()
            {
                let part = free_name(folder, &clean(top), true, ".part", |p| std::fs::create_dir(p))?.0;
                chosen.part = Some(part.clone());
                inbox.notes.add(&Note::Folder { top: top.into(), part });
            }
            std::fs::create_dir_all(inbox.place(path)?)?;
        }
        Ok(inbox)
    }

    fn empty(folder: &Path, notes: &Path) -> Inbox {
        Inbox {
            folder: folder.into(),
            chosen: BTreeMap::new(),
            writing: None,
            notes: Notes(notes.into(), None),
            complete: 0,
            partial: None,
            keep: false,
            unsynced: Default::default(),
            saved: Vec::new(),
        }
    }

    /// What was going on according to notes, for showing it.
    pub fn look(notes: &Path) -> io::Result<(About, Offer, u64)> {
        let (inbox, about, offer, _) = Inbox::read(notes)?;
        let done = inbox.already(&offer);
        Ok((about, offer, done))
    }

    /// Carries on with the same offer as before. Anything that isn't as it was is an error, and everything is removed.
    pub fn resume(notes: &Path, offer: &Offer) -> io::Result<Inbox> {
        let (mut inbox, _, before, extra) = Inbox::read(notes)?;
        inbox.keep = false;
        // These may not be complete, and are sent again.
        for path in extra {
            let _ = std::fs::remove_file(&path);
            inbox.chosen.values_mut().filter(|c| c.part.as_ref() == Some(&path)).for_each(|c| c.part = None);
        }
        if *offer != before {
            return Err(unusable("it isn't the same any more"));
        }
        for chosen in inbox.chosen.values() {
            chosen.part.iter().try_for_each(|part| part.symlink_metadata().map(drop))?;
        }
        Ok(inbox)
    }

    /// Removes what is left of a transfer that stopped.
    pub fn forget(notes: &Path) {
        match Inbox::read(notes) {
            Ok((mut inbox, _, _, extra)) => {
                extra.iter().for_each(|path| drop(std::fs::remove_file(path)));
                inbox.chosen.values_mut().filter(|c| c.part.as_ref().is_some_and(|p| extra.contains(p))).for_each(|c| {
                    c.part = None;
                });
                inbox.keep = false;
            }
            Err(_) => drop(std::fs::remove_file(notes)),
        }
    }

    /// Changes nothing. The last ones are files that were started after the first one that isn't complete.
    fn read(path: &Path) -> io::Result<(Inbox, About, Offer, Vec<PathBuf>)> {
        let text = std::fs::read(path)?;
        // The last line may have been cut off.
        let mut notes = text.split(|&b| b == b'\n').map_while(|line| serde_json::from_slice::<Note>(line).ok());
        let Some(Note::Begin { about, offer, folder }) = notes.next() else {
            return Err(unusable("the notes make no sense"));
        };
        let mut inbox = Inbox::empty(&folder, path);
        inbox.keep = true;
        inbox.expect(&offer)?;
        let mut started = BTreeMap::new();
        for note in notes {
            match note {
                Note::Folder { top, part } => inbox.chosen.get_mut(&top).into_iter().for_each(|c| {
                    c.part = Some(part.clone());
                }),
                Note::File { number, path } => drop(started.insert(number, path)),
                Note::Done { files } => inbox.complete = files.min(offer.files.len()),
                Note::Saved { top, path } => {
                    inbox.chosen.get_mut(&top).into_iter().for_each(|c| (c.part, c.files_left) = (None, 0));
                    inbox.saved.push(path);
                }
                Note::Begin { .. } => return Err(unusable("the notes make no sense")),
            }
        }
        for (number, listed) in offer.files.iter().enumerate() {
            let top = listed.path.split('/').next().unwrap_or_default();
            let Some(chosen) = inbox.chosen.get_mut(top) else { continue };
            if number < inbox.complete {
                chosen.files_left = chosen.files_left.saturating_sub(1);
            }
            // It's saved as soon as it's complete, unless the app ended just then.
            let was_saved = chosen.files_left == 0 && number >= inbox.complete;
            if !chosen.is_folder && !was_saved && let Some(path) = started.get(&number) && path.exists() {
                chosen.part = Some(path.clone());
            }
        }
        inbox.partial = started.get(&inbox.complete).cloned();
        let extra = started.range(inbox.complete + 1..).map(|(_, path)| path.clone()).collect();
        // Opened last, so that an error leaves everything as it was.
        inbox.notes.1 = Some(OpenOptions::new().append(true).open(path)?);
        Ok((inbox, about, offer, extra))
    }

    /// How many files are complete.
    pub fn complete(&self) -> usize {
        self.complete
    }

    /// How many bytes are there, without checking them.
    pub fn already(&self, offer: &Offer) -> u64 {
        let complete: u64 = offer.files[..self.complete].iter().map(|f| f.size).sum();
        let most = offer.files.get(self.complete).map_or(0, |f| f.size);
        let partial = self.partial.as_ref().and_then(|p| p.metadata().ok()).map_or(0, |about| about.len().min(most));
        complete + partial
    }

    /// Leaves everything as it is, to carry on later. Returns whether that is possible.
    pub fn keep(&mut self) -> bool {
        self.keep = self.notes.1.is_some();
        self.keep
    }

    /// Takes in what will arrive.
    fn expect(&mut self, offer: &Offer) -> io::Result<()> {
        for path in &offer.folders {
            let top = path.split('/').next().unwrap_or_default();
            self.chosen.entry(top.into()).or_insert(Chosen { is_folder: true, files_left: 0, part: None });
        }
        for Listed { path, .. } in &offer.files {
            let (top, is_folder) = match path.split_once('/') {
                Some((top, _)) => (top, true),
                None => (path.as_str(), false),
            };
            let new = || Chosen { is_folder: false, files_left: 0, part: None };
            let chosen = self.chosen.entry(top.into()).or_insert_with(new);
            if chosen.is_folder != is_folder || (!is_folder && chosen.files_left > 0) {
                return Err(unusable("the list of files makes no sense"));
            }
            chosen.files_left += 1;
        }
        Ok(())
    }

    /// Where something in a chosen folder goes.
    fn place(&self, path: &str) -> io::Result<PathBuf> {
        let mut parts = path.split('/');
        let top = self.chosen.get(parts.next().unwrap_or_default()).and_then(|c| c.part.clone());
        let top = top.ok_or_else(|| unusable("the list of files makes no sense"))?;
        Ok(parts.fold(top, |all, part| all.join(clean(part))))
    }

    /// Begins with the next file, and returns how much of it is there already. Calls `tick` now and then meanwhile, which
    /// can stop it.
    pub fn start(&mut self, listed: &Listed, tick: &mut dyn FnMut() -> bool) -> io::Result<u64> {
        if let Some(path) = self.partial.take()
            && let Ok(mut file) = OpenOptions::new().read(true).write(true).open(&path)
        {
            let (mut hash, mut block, mut got) = (Sha256::new(), vec![0; 256 * 1024], 0);
            file.set_len(file.metadata()?.len().min(listed.size))?;
            loop {
                let more = file.read(&mut block)?;
                if more == 0 {
                    break;
                }
                hash.update(&block[..more]);
                got += more as u64;
                if !tick() {
                    self.partial = Some(path);
                    return Err(io::Error::other("stopped"));
                }
            }
            let top = listed.path.split('/').next().unwrap_or_default().into();
            self.writing = Some(Writing { top, file, hash, modified: listed.modified });
            return Ok(got);
        }
        let make = |p: &Path| OpenOptions::new().write(true).create_new(true).open(p);
        let (top, file) = match listed.path.rsplit_once('/') {
            Some((folder, name)) => {
                // Different names can become the same one, such as on a disk that doesn't tell a from A.
                let (path, file) = free_name(&self.place(folder)?, &clean(name), false, "", make)?;
                self.notes.add(&Note::File { number: self.complete, path });
                (listed.path.split('/').next().unwrap_or_default(), file)
            }
            None => {
                let (part, file) = free_name(&self.folder, &clean(&listed.path), false, ".part", make)?;
                if let Some(chosen) = self.chosen.get_mut(&listed.path) {
                    chosen.part = Some(part.clone());
                }
                self.notes.add(&Note::File { number: self.complete, path: part });
                (listed.path.as_str(), file)
            }
        };
        let modified = listed.modified;
        self.writing = Some(Writing { top: top.into(), file, hash: Sha256::new(), modified });
        Ok(0)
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
        })?;
        self.notes.add(&Note::Done { files: self.complete });
        Ok(())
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
        self.complete += 1;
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
        self.notes.add(&Note::Saved { top: top.into(), path: path.clone() });
        self.saved.push(path);
        Ok(())
    }
}

/// Removes what isn't complete, unless it's kept for later.
impl Drop for Inbox {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        self.notes.remove();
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

    fn offer(files: &[Listed], folders: &[&str]) -> Offer {
        Offer { files: files.into(), folders: folders.iter().map(|f| f.to_string()).collect(), picture: false }
    }

    fn inbox(to: &Path, offer: &Offer) -> io::Result<Inbox> {
        let about = About { name: "Alpha".into(), at: 5 };
        Inbox::new(to, offer, about, &to.with_extension("log"))
    }

    fn save(inbox: &mut Inbox, listed: &Listed) {
        assert_eq!(inbox.start(listed, &mut || true).unwrap(), 0);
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
        let mut inbox = inbox(&to, &offer(&files, &["v1.2", "v1.2/inner", "empty"])).unwrap();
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
        let mut inbox = inbox(&to, &offer(&files, &["folder"])).unwrap();
        save(&mut inbox, &files[0]);
        save(&mut inbox, &files[2]);
        inbox.start(&files[1], &mut || true).unwrap();
        assert_eq!(names(&to), ["damaged.part", "done", "folder.part"]);
        assert!(!inbox.finish("something else").unwrap());
        drop(inbox);
        assert_eq!(names(&to), ["done"]);
        std::fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn carries_on_later() {
        let to = folder();
        let notes = to.with_extension("log");
        let files = [listed("first"), listed("f/a"), listed("f/b"), listed("last")];
        let all = offer(&files, &["f", "f/empty"]);
        let mut first = inbox(&to, &all).unwrap();
        save(&mut first, &files[0]);
        save(&mut first, &files[1]);
        first.sync().unwrap();
        first.start(&files[2], &mut || true).unwrap();
        first.write(b"h").unwrap();
        assert!(first.keep());
        drop(first);
        assert_eq!(names(&to), ["f.part", "first"]);
        let (about, seen, done) = Inbox::look(&notes).unwrap();
        assert_eq!((about.at, seen == all, done), (5, true, 5));

        let mut again = Inbox::resume(&notes, &all).unwrap();
        assert_eq!(again.complete(), 2);
        assert_eq!(again.start(&files[2], &mut || true).unwrap(), 1);
        again.write(b"i").unwrap();
        assert!(again.finish(&hex::encode(Sha256::digest(b"hi"))).unwrap());
        save(&mut again, &files[3]);
        again.close().unwrap();
        assert_eq!(again.saved.len(), 3);
        drop(again);
        assert_eq!(names(&to), ["f", "first", "last"]);
        assert_eq!(names(&to.join("f")), ["a", "b", "empty"]);
        assert_eq!(std::fs::read(to.join("f/b")).unwrap(), b"hi");
        assert!(!notes.exists());
        std::fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn starts_over_if_something_changed() {
        let to = folder();
        let notes = to.with_extension("log");
        let files = [listed("a"), listed("b")];
        let half = || {
            let mut inbox = inbox(&to, &offer(&files, &[])).unwrap();
            inbox.start(&files[0], &mut || true).unwrap();
            inbox.write(b"h").unwrap();
            assert!(inbox.keep());
        };
        half();
        assert!(Inbox::resume(&notes, &offer(&files[..1], &[])).is_err());
        assert!(names(&to).is_empty() && !notes.exists());
        half();
        std::fs::remove_file(to.join("a.part")).unwrap();
        let resumed = Inbox::resume(&notes, &offer(&files, &[]));
        assert!(resumed.is_ok_and(|mut r| r.start(&files[0], &mut || true).unwrap() == 0));
        half();
        Inbox::forget(&notes);
        assert!(names(&to).is_empty() && !notes.exists());
        // The end of the notes may be missing after a crash.
        half();
        let text = std::fs::read(&notes).unwrap();
        std::fs::write(&notes, &text[..text.len() - 3]).unwrap();
        assert_eq!(Inbox::look(&notes).unwrap().2, 0);
        std::fs::write(&notes, "nonsense").unwrap();
        assert!(Inbox::look(&notes).is_err());
        Inbox::forget(&notes);
        assert!(!notes.exists());
        std::fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn stays_in_its_folder() {
        let outside = folder();
        let to = outside.join("to");
        std::fs::create_dir(&to).unwrap();
        for path in ["..", "/", "", "../up", "a/../../up", "/etc/x", "C:\\x", "C:/x", "a//b", "./x", "..\\up"] {
            let folders: Vec<_> = path.rsplit_once('/').map(|(f, _)| f).into_iter().collect();
            let Ok(mut inbox) = inbox(&to, &offer(&[listed(path)], &folders)) else { continue };
            save(&mut inbox, &listed(path));
            inbox.close().unwrap();
        }
        assert_eq!(names(&outside), ["to"]);
        // Inside of a folder that wasn't listed, or both a file and a folder.
        assert!(inbox(&to, &offer(&[listed("x/y")], &[])).is_err());
        assert!(inbox(&to, &offer(&[listed("x")], &["x"])).is_err());
        assert!(inbox(&to, &offer(&[listed("x"), listed("x")], &[])).is_err());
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
