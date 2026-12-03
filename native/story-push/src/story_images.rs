//! ST-218: images filed with a new story. `story new --image` and MCP `story_create` hand their
//! images here. Every image is validated before anything is written: the format is read from the
//! magic bytes (PNG, JPEG, GIF, WebP; never SVG, which can carry script), each is at most
//! [`MAX_BYTES`], and a story takes at most [`MAX_IMAGES`]. The files land in
//! `<backlogDir>/assets/<ID>/<n>-<slug>.<ext>` and the story links them from `## Images` with a
//! path relative to the story file, so the link works in the repository as it stands.

use crate::lenient_story::Js;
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

/// The file name of image `index` (0-based over every image of the story): `<n>-<slug>.<ext>`.
fn file_name(index: usize, image: &Image) -> String {
    format!("{}-{}.{}", index + 1, image.slug, image.format.extension())
}

/// The path of image `index` of story `id`, relative to the backlog directory.
fn relative(id: &str, index: usize, image: &Image) -> String {
    format!("{ASSETS}/{id}/{}", file_name(index, image))
}

/// The `## Images` lines of `images`, the first of them image number `first + 1` of story `id`.
pub(crate) fn section(id: &str, images: &[Image], first: usize) -> String {
    images
        .iter()
        .enumerate()
        .map(|(i, image)| format!("![{}]({})", image.alt, relative(id, first + i, image)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The file names that `images` take when the first is image number `first + 1`.
pub(crate) fn names(images: &[Image], first: usize) -> Vec<String> {
    images
        .iter()
        .enumerate()
        .map(|(i, image)| file_name(first + i, image))
        .collect()
}

/// The images that `--image PATH` names, each validated (ST-218, ST-219).
pub(crate) fn from_paths(paths: &[&str]) -> Result<Vec<Image>, String> {
    check_count(paths.len())?;
    paths
        .iter()
        .map(|path| Image::from_file(Path::new(path)))
        .collect()
}

/// What story `id` already holds under `dir/assets/<id>/`: the highest `<n>-` number, which the
/// next image follows, and how many files there are.
pub(crate) fn existing(dir: &Path, id: &str) -> Result<(usize, usize), String> {
    let folder = dir.join(ASSETS).join(id);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(format!("{}: {e}", folder.display())),
    };
    let (mut last, mut count) = (0, 0);
    for entry in entries {
        let name = entry
            .map_err(|e| format!("{}: {e}", folder.display()))?
            .file_name();
        let name = name.to_string_lossy();
        count += 1;
        if let Some(n) = name
            .split_once('-')
            .and_then(|(n, _)| n.parse::<usize>().ok())
        {
            last = last.max(n);
        }
    }
    Ok((last, count))
}

/// `story` with the lines of `images` appended to `## Images`. A story without the section
/// gets it just before `## Changelog`, or last when it has no changelog.
pub(crate) fn attach(story: &Js, id: &str, images: &[Image], first: usize) -> Js {
    let lines = section(id, images, first);
    let sections = story.get("sections");
    let mut props = sections.props().to_vec();
    match props.iter_mut().find(|(name, _)| name == SECTION) {
        Some((_, body)) => {
            let prev = body.string().trim_end().to_owned();
            *body = Js::Str(if prev.is_empty() {
                lines
            } else {
                format!("{prev}\n{lines}")
            });
        }
        None => {
            let at = props
                .iter()
                .position(|(name, _)| name == "Changelog")
                .unwrap_or(props.len());
            props.insert(at, (SECTION.into(), Js::Str(lines)));
        }
    }
    let mut next = story.props().to_vec();
    Js::set(&mut next, "sections", Js::Obj(props));
    Js::Obj(next)
}

/// Writes the images of story `id` under `dir/assets/<id>/`. A file that exists is never
/// replaced. On any failure the files this call wrote are removed again, so the caller can
/// treat the write as all or nothing and compensate for the story file it made.
pub(crate) fn save(
    dir: &Path,
    id: &str,
    images: &[Image],
    first: usize,
) -> Result<Vec<PathBuf>, String> {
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
            let path = folder.join(file_name(first + i, image));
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
        let error = save(&dir, "ST-001", &[a.clone(), b], 0).unwrap_err();
        assert!(error.contains("ST-001"), "{error}");
        assert!(!dir.join("assets/ST-001/1-a.png").exists());
        assert_eq!(
            fs::read(dir.join("assets/ST-001/2-b.png")).unwrap(),
            b"keep"
        );

        let written = save(&dir, "ST-002", &[a], 0).unwrap();
        assert_eq!(written, [dir.join("assets/ST-002/1-a.png")]);
        assert!(save(&dir, "../x", &[], 0).unwrap().is_empty());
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
