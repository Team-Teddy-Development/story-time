//! ST-218: images filed with a new story. `story new --image` and MCP `story_create` hand their
//! images here. Every image is validated before anything is written: the format is read from the
//! magic bytes (PNG, JPEG, GIF, WebP; never SVG, which can carry script), each is at most
//! [`MAX_BYTES`], and a story takes at most [`MAX_IMAGES`]. The files land in
//! `<backlogDir>/assets/<ID>/<n>-<slug>.<ext>` and the story links them from `## Images` with a
//! path relative to the story file, so the link works in the repository as it stands.
//!
//! ST-219: `story set --image` adds images to a story that exists through [`attach`], a small
//! saga: validate, write the assets, save the story through a [`StoryStore`]; when the save
//! fails, the compensation removes the assets it wrote.

use crate::lenient_story::{append_changelog, Js};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The most images one story takes.
pub(crate) const MAX_IMAGES: usize = 10;
/// The most bytes one image may hold: 5 MiB.
pub(crate) const MAX_BYTES: usize = 5 * 1024 * 1024;
/// The directory, inside the backlog directory, that holds the assets of each story.
pub(crate) const ASSETS: &str = "assets";
/// The section that links the images of a story.
pub(crate) const SECTION: &str = "Images";

const ACCEPTED: &str = "PNG, JPEG, GIF or WebP";
const SLUG_MAX: usize = 40;
const ALT_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Png,
    Jpeg,
    Gif,
    Webp,
}
impl Format {
    /// The format that the magic bytes of `bytes` name, if it is one this module accepts.
    pub(crate) fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }
}

/// One validated image, not yet written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Image {
    slug: String,
    alt: String,
    format: Format,
    bytes: Vec<u8>,
}

impl Image {
    /// An image from bytes the caller already holds. `name` is a file name (a path keeps only
    /// its last part); `alt` defaults to the name without its extension. `mime`, when given,
    /// must agree with the magic bytes.
    pub(crate) fn from_bytes(
        name: &str,
        bytes: Vec<u8>,
        alt: Option<&str>,
        mime: Option<&str>,
    ) -> Result<Self, String> {
        let base = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
        if base.is_empty() {
            return Err("An image needs a file name.".into());
        }
        if bytes.len() > MAX_BYTES {
            return Err(format!("{base}: an image may hold at most 5 MiB."));
        }
        let format = Format::detect(&bytes)
            .ok_or_else(|| format!("{base}: an image must be {ACCEPTED}."))?;
        if let Some(mime) = mime {
            check_mime(base, format, mime)?;
        }
        let stem = match base.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem,
            _ => base,
        };
        let alt = clean_alt(alt.filter(|a| !a.trim().is_empty()).unwrap_or(stem));
        Ok(Self {
            slug: slug(stem),
            alt,
            format,
            bytes,
        })
    }

    /// Refuses a declared media type that the bytes do not have. A blank one is no claim.
    pub(crate) fn expect_mime(&self, name: &str, mime: &str) -> Result<(), String> {
        check_mime(name, self.format, mime)
    }

    /// An image read from a file. The size is checked before the bytes are read.
    pub(crate) fn from_file(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let file = fs::File::open(path).map_err(|e| format!("{shown}: {e}"))?;
        let meta = file.metadata().map_err(|e| format!("{shown}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{shown}: not a file."));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if meta.len() > MAX_BYTES as u64 {
            return Err(format!("{name}: an image may hold at most 5 MiB."));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{shown}: {e}"))?;
        Self::from_bytes(&name, bytes, None, None)
    }
}

fn check_mime(name: &str, format: Format, mime: &str) -> Result<(), String> {
    let mime = mime.trim().to_ascii_lowercase();
    let alias = mime == "image/jpg" && format == Format::Jpeg;
    if mime.is_empty() || mime == format.mime() || alias {
        return Ok(());
    }
    Err(format!(
        "{name}: the bytes are {}, not {mime}.",
        format.mime()
    ))
}

/// Refuses more than [`MAX_IMAGES`] images.
pub(crate) fn check_count(count: usize) -> Result<(), String> {
    if count > MAX_IMAGES {
        return Err(format!(
            "A story takes at most {MAX_IMAGES} images; {count} were given."
        ));
    }
    Ok(())
}

/// The file name of image `index` (0-based): `<n>-<slug>.<ext>`.
fn file_name(index: usize, image: &Image) -> String {
    format!("{}-{}.{}", index + 1, image.slug, image.format.extension())
}

/// The path of image `index` of story `id`, relative to the backlog directory.
fn relative(id: &str, index: usize, image: &Image) -> String {
    format!("{ASSETS}/{id}/{}", file_name(index, image))
}

/// The body of the `## Images` section of story `id`: one markdown image per line.
pub(crate) fn section(id: &str, images: &[Image]) -> String {
    section_from(id, 0, images)
}

/// The `## Images` lines of `images` numbered from image `start` (0-based) onward.
fn section_from(id: &str, start: usize, images: &[Image]) -> String {
    images
        .iter()
        .enumerate()
        .map(|(i, image)| format!("![{}]({})", image.alt, relative(id, start + i, image)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Writes the images of story `id` under `dir/assets/<id>/`. A file that exists is never
/// replaced. On any failure the files this call wrote are removed again, so the caller can
/// treat the write as all or nothing and compensate for the story file it made.
pub(crate) fn save(dir: &Path, id: &str, images: &[Image]) -> Result<Vec<PathBuf>, String> {
    save_from(dir, id, 0, images)
}

/// [`save`], numbering the files from image `start` (0-based) onward.
fn save_from(dir: &Path, id: &str, start: usize, images: &[Image]) -> Result<Vec<PathBuf>, String> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    if !crate::valid_id(id) {
        return Err(format!("Invalid story id: {id}"));
    }
    let folder = dir.join(ASSETS).join(id);
    let made_folder = !folder.exists();
    let mut written = Vec::new();
    let outcome = (|| -> io::Result<()> {
        fs::create_dir_all(&folder)?;
        for (i, image) in images.iter().enumerate() {
            let path = folder.join(file_name(start + i, image));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            written.push(path);
            io::Write::write_all(&mut file, &image.bytes)?;
            file.sync_all()?;
        }
        Ok(())
    })();
    match outcome {
        Ok(()) => Ok(written),
        Err(e) => {
            remove(&written, made_folder.then_some(folder.as_path()));
            Err(format!("{}: {e}", folder.display()))
        }
    }
}

/// Where [`attach`] saves the story: the port that `story set` fills with the backlog directory.
pub(crate) trait StoryStore {
    fn save(&self, story: &Js) -> Result<(), String>;
}

/// The images already filed for story `id`: how many files `assets/<id>/` holds, and the highest
/// `<n>` among their `<n>-` prefixes, so a new image never takes a number in use.
#[derive(Debug, Default, PartialEq, Eq)]
struct Filed {
    count: usize,
    last: usize,
}

fn filed(dir: &Path, id: &str) -> Result<Filed, String> {
    let folder = dir.join(ASSETS).join(id);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Filed::default()),
        Err(e) => return Err(format!("{}: {e}", folder.display())),
    };
    let mut seen = Filed::default();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", folder.display()))?;
        if !entry.path().is_file() {
            continue;
        }
        seen.count += 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(n) = name
            .split_once('-')
            .and_then(|(n, _)| n.parse::<usize>().ok())
        {
            seen.last = seen.last.max(n);
        }
    }
    Ok(seen)
}

/// `story` with `lines` appended to its `## Images` section, which is made just before
/// `## Changelog` (or last) when the story has none.
fn with_section(story: &Js, lines: &str) -> Js {
    let mut sections = story.get("sections").props().to_vec();
    match sections.iter_mut().find(|(k, _)| k == SECTION) {
        Some((_, body)) => {
            let prev = body.string();
            let prev = prev.trim_end();
            *body = Js::Str(if prev.is_empty() {
                lines.to_owned()
            } else {
                format!("{prev}\n{lines}")
            });
        }
        None => {
            let at = sections
                .iter()
                .position(|(k, _)| k == "Changelog")
                .unwrap_or(sections.len());
            sections.insert(at, (SECTION.into(), Js::Str(lines.to_owned())));
        }
    }
    let mut next = story.props().to_vec();
    Js::set(&mut next, "sections", Js::Obj(sections));
    Js::Obj(next)
}

/// Adds validated `images` to an existing `story` (ST-219) and saves it through `store`.
///
/// The saga: refuse past [`MAX_IMAGES`] filed images, write the assets numbered after the ones
/// filed, link them under `## Images` with one changelog line each (dated `date`), then save the
/// story. When the save fails, the compensation removes the assets this call wrote, so the
/// backlog is left as it was. With no images the story is saved as given.
pub(crate) fn attach(
    dir: &Path,
    story: &Js,
    images: &[Image],
    date: &str,
    store: &dyn StoryStore,
) -> Result<Js, String> {
    if images.is_empty() {
        store.save(story)?;
        return Ok(story.clone());
    }
    let id = story.get("id").string();
    if !crate::valid_id(&id) {
        return Err(format!("Invalid story id: {id}"));
    }
    let already = filed(dir, &id)?;
    check_count(already.count + images.len())?;

    let mut next = with_section(story, &section_from(&id, already.last, images));
    for (i, image) in images.iter().enumerate() {
        let line = format!("image added {}", relative(&id, already.last + i, image));
        next = append_changelog(&next, &line, date);
    }

    let folder = dir.join(ASSETS).join(&id);
    let made_folder = !folder.exists();
    let written = save_from(dir, &id, already.last, images)?;
    if let Err(error) = store.save(&next) {
        remove(&written, made_folder.then_some(folder.as_path()));
        return Err(error);
    }
    Ok(next)
}

/// Removes `files`, then `folder` (and the `assets` directory above it) when they are empty.
pub(crate) fn remove(files: &[PathBuf], folder: Option<&Path>) {
    for file in files {
        let _ = fs::remove_file(file);
    }
    if let Some(folder) = folder {
        let _ = fs::remove_dir(folder);
        if let Some(assets) = folder.parent() {
            let _ = fs::remove_dir(assets);
        }
    }
}

/// `stem` as lower-case ASCII words joined by `-`, at most [`SLUG_MAX`] characters.
fn slug(stem: &str) -> String {
    let mut out = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= SLUG_MAX {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "image".into()
    } else {
        out.to_owned()
    }
}

/// Alt text that cannot end the markdown image early or break its line.
fn clean_alt(alt: &str) -> String {
    let cleaned: String = alt
        .chars()
        .map(|c| match c {
            '[' | ']' => ' ',
            c if c.is_control() || crate::lenient_story::line_terminator(c) => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    words.join(" ").chars().take(ALT_MAX).collect()
}

/// The GitHub card form of `body`: each link to `assets/<ID>/<file>` points at the raw file on
/// the default branch of `repo`, so the issue shows the image once the asset is merged.
pub(crate) fn github_links(body: &str, repo: &str, backlog: &str) -> String {
    let backlog = backlog.trim_matches('/');
    let target = format!("](https://github.com/{repo}/raw/HEAD/{backlog}/{ASSETS}/");
    body.replace(&format!("]({ASSETS}/"), &target)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    #[test]
    fn detect_reads_the_magic_bytes_and_refuses_svg_and_short_input() {
        assert_eq!(Format::detect(PNG), Some(Format::Png));
        assert_eq!(Format::detect(b"\xff\xd8\xff\xdb"), Some(Format::Jpeg));
        assert_eq!(Format::detect(b"GIF87a.."), Some(Format::Gif));
        assert_eq!(Format::detect(b"RIFF\0\0\0\0WEBPVP8 "), Some(Format::Webp));
        assert_eq!(Format::detect(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(Format::detect(b"<svg/>"), None);
        assert_eq!(Format::detect(b""), None);
    }

    #[test]
    fn a_name_becomes_a_safe_slug_and_keeps_its_words_as_alt() {
        let image =
            Image::from_bytes("../../etc/Login Screen (v2).PNG", PNG.to_vec(), None, None).unwrap();
        assert_eq!(image.slug, "login-screen-v2");
        assert_eq!(image.alt, "Login Screen (v2)");
        assert_eq!(file_name(0, &image), "1-login-screen-v2.png");
        let odd = Image::from_bytes("åäö.png", PNG.to_vec(), Some("a]b\n[c"), None).unwrap();
        assert_eq!(odd.slug, "image");
        assert_eq!(odd.alt, "a b c");
        let long = Image::from_bytes(&"x".repeat(90), PNG.to_vec(), None, None).unwrap();
        assert_eq!(long.slug.len(), SLUG_MAX);
    }

    #[test]
    fn from_bytes_refuses_a_blank_name_a_wrong_mime_and_an_oversized_image() {
        assert!(Image::from_bytes(" ", PNG.to_vec(), None, None).is_err());
        let wrong = Image::from_bytes("a.png", PNG.to_vec(), None, Some("image/jpeg"));
        assert!(wrong.unwrap_err().contains("not image/jpeg"));
        assert!(Image::from_bytes("a.png", PNG.to_vec(), None, Some("IMAGE/PNG")).is_ok());
        let jpeg = b"\xff\xd8\xff\xe0".to_vec();
        assert!(Image::from_bytes("a.jpg", jpeg, None, Some("image/jpg")).is_ok());
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES + 1, 0);
        assert!(Image::from_bytes("a.png", big, None, None)
            .unwrap_err()
            .contains("5 MiB"));
    }

    #[test]
    fn check_count_allows_ten() {
        assert!(check_count(MAX_IMAGES).is_ok());
        assert!(check_count(MAX_IMAGES + 1)
            .unwrap_err()
            .contains("at most 10 images"));
    }

    #[test]
    fn save_never_replaces_a_file_and_undoes_its_own_writes() {
        let dir = std::env::temp_dir().join(format!("story-images-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let a = Image::from_bytes("a.png", PNG.to_vec(), None, None).unwrap();
        let b = Image::from_bytes("b.png", PNG.to_vec(), None, None).unwrap();
        fs::create_dir_all(dir.join("assets/ST-001")).unwrap();
        fs::write(dir.join("assets/ST-001/2-b.png"), b"keep").unwrap();
        let error = save(&dir, "ST-001", &[a.clone(), b]).unwrap_err();
        assert!(error.contains("ST-001"), "{error}");
        assert!(!dir.join("assets/ST-001/1-a.png").exists());
        assert_eq!(
            fs::read(dir.join("assets/ST-001/2-b.png")).unwrap(),
            b"keep"
        );

        let written = save(&dir, "ST-002", &[a]).unwrap();
        assert_eq!(written, [dir.join("assets/ST-002/1-a.png")]);
        assert!(save(&dir, "../x", &[]).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    struct FailingStore;
    impl StoryStore for FailingStore {
        fn save(&self, _: &Js) -> Result<(), String> {
            Err("disk full".into())
        }
    }
    struct KeepingStore(std::cell::RefCell<Option<Js>>);
    impl StoryStore for KeepingStore {
        fn save(&self, story: &Js) -> Result<(), String> {
            *self.0.borrow_mut() = Some(story.clone());
            Ok(())
        }
    }

    fn story(id: &str, sections: Vec<(&str, &str)>) -> Js {
        Js::Obj(vec![
            ("id".into(), Js::Str(id.into())),
            (
                "sections".into(),
                Js::Obj(
                    sections
                        .into_iter()
                        .map(|(k, v)| (k.to_owned(), Js::Str(v.into())))
                        .collect(),
                ),
            ),
        ])
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("story-attach-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    // ST-219 AC4: the compensation of the attach saga.
    #[test]
    fn attach_removes_the_assets_it_wrote_when_the_story_cannot_be_saved() {
        let dir = scratch("fail");
        let image = Image::from_bytes("a.png", PNG.to_vec(), None, None).unwrap();
        let before = story("ST-001", vec![("Changelog", "- 2026-01-01 created")]);
        let error = attach(
            &dir,
            &before,
            std::slice::from_ref(&image),
            "2026-01-02",
            &FailingStore,
        )
        .unwrap_err();
        assert!(error.contains("disk full"), "{error}");
        assert!(!dir.join(ASSETS).exists(), "a new assets folder is removed");

        fs::create_dir_all(dir.join("assets/ST-001")).unwrap();
        fs::write(dir.join("assets/ST-001/1-old.png"), PNG).unwrap();
        attach(&dir, &before, &[image], "2026-01-02", &FailingStore).unwrap_err();
        assert!(!dir.join("assets/ST-001/2-a.png").exists());
        assert_eq!(fs::read(dir.join("assets/ST-001/1-old.png")).unwrap(), PNG);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_numbers_after_the_filed_images_and_merges_the_section() {
        let dir = scratch("ok");
        fs::create_dir_all(dir.join("assets/ST-001")).unwrap();
        fs::write(dir.join("assets/ST-001/3-old.png"), PNG).unwrap();
        let before = story(
            "ST-001",
            vec![
                ("Story", "s"),
                ("Images", "![old](assets/ST-001/3-old.png)"),
                ("Changelog", "- 2026-01-01 created"),
            ],
        );
        let image = Image::from_bytes("new.png", PNG.to_vec(), None, None).unwrap();
        let store = KeepingStore(Default::default());
        let saved = attach(&dir, &before, &[image], "2026-01-02", &store).unwrap();
        assert_eq!(store.0.borrow().as_ref(), Some(&saved));
        assert!(dir.join("assets/ST-001/4-new.png").exists());
        let sections = saved.get("sections");
        assert_eq!(
            sections.get("Images").string(),
            "![old](assets/ST-001/3-old.png)\n![new](assets/ST-001/4-new.png)"
        );
        assert_eq!(
            sections.get("Changelog").string(),
            "- 2026-01-01 created\n- 2026-01-02 image added assets/ST-001/4-new.png"
        );

        let plain = story("ST-002", vec![("Story", "s"), ("Changelog", "- c")]);
        let image = Image::from_bytes("x.gif", b"GIF89a..".to_vec(), None, None).unwrap();
        let saved = attach(&dir, &plain, &[image], "2026-01-02", &store).unwrap();
        let keys: Vec<&str> = saved
            .get("sections")
            .props()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys, ["Story", "Images", "Changelog"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_refuses_past_ten_filed_images_before_writing() {
        let dir = scratch("count");
        fs::create_dir_all(dir.join("assets/ST-001")).unwrap();
        for n in 1..=10 {
            fs::write(dir.join(format!("assets/ST-001/{n}-x.png")), PNG).unwrap();
        }
        let image = Image::from_bytes("a.png", PNG.to_vec(), None, None).unwrap();
        let before = story("ST-001", vec![("Changelog", "- c")]);
        let store = KeepingStore(Default::default());
        let error = attach(&dir, &before, &[image], "2026-01-02", &store).unwrap_err();
        assert!(error.contains("at most 10 images"), "{error}");
        assert!(store.0.borrow().is_none());
        assert!(!dir.join("assets/ST-001/11-a.png").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn github_links_rewrites_only_asset_links() {
        let body = "![a](assets/ST-1/1-a.png) [doc](docs/x.md) ![b](https://e.x/b.png)";
        assert_eq!(
            github_links(body, "o/r", "/backlog/"),
            "![a](https://github.com/o/r/raw/HEAD/backlog/assets/ST-1/1-a.png) [doc](docs/x.md) ![b](https://e.x/b.png)"
        );
    }
}
