//! The blocks of an ACP prompt, as the engine's message.

use std::path::Path;

use agent_client_protocol::v1::schema::{ContentBlock, EmbeddedResourceResource};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use url::Url;

#[derive(Debug, Default, PartialEq)]
pub struct Prompt {
    pub message: String,
    /// Picture files as they came, not yet fit to size.
    pub images: Vec<Vec<u8>>,
}

/// The most text of one embedded file, in bytes.
const LIMIT: usize = 256 * 1024;

/// `blocks` in their order. A linked file becomes its path, shorter inside
/// `cwd`; the agent reads it.
pub fn prompt(blocks: &[ContentBlock], cwd: &Path) -> Result<Prompt, String> {
    let mut out = Prompt::default();
    for block in blocks {
        match block {
            ContentBlock::Text(t) => join(&mut out.message, &t.text),
            ContentBlock::ResourceLink(l) => join(&mut out.message, &mention(&l.uri, cwd)),
            ContentBlock::Image(i) => out.images.push(picture(&i.data)?),
            ContentBlock::Audio(_) => return Err("evo cannot read audio".into()),
            ContentBlock::Resource(r) => match &r.resource {
                EmbeddedResourceResource::TextResourceContents(t) => {
                    if !out.message.is_empty() {
                        out.message.push_str("\n\n");
                    }
                    embedded(
                        &mut out.message,
                        &file_path(&t.uri, cwd).unwrap_or_else(|| t.uri.clone()),
                        &t.text,
                    );
                    out.message.push_str("\n\n");
                }
                EmbeddedResourceResource::BlobResourceContents(b) => {
                    if b.mime_type
                        .as_deref()
                        .is_some_and(|m| m.starts_with("image/"))
                    {
                        out.images.push(picture(&b.blob)?);
                    } else {
                        join(&mut out.message, &mention(&b.uri, cwd));
                    }
                }
                _ => return Err("evo cannot read this kind of content".into()),
            },
            _ => return Err("evo cannot read this kind of content".into()),
        }
    }
    if out.message.trim().is_empty() && out.images.is_empty() {
        return Err("the message is empty".into());
    }
    out.message.truncate(out.message.trim_end().len());
    // A linked file must not pass for a slash command the person typed.
    let typed =
        |block: &&ContentBlock| !matches!(block, ContentBlock::Text(t) if t.text.trim().is_empty());
    let first = blocks.iter().find(typed);
    if !matches!(first, Some(ContentBlock::Text(_))) && out.message.trim_start().starts_with('/') {
        out.message.insert_str(0, "See ");
    }
    Ok(out)
}

/// The path of a `file:` URI, shorter inside `cwd` with `/`.
fn file_path(uri: &str, cwd: &Path) -> Option<String> {
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let path = url.to_file_path().ok()?;
    Some(match path.strip_prefix(cwd) {
        Ok(short) if !short.as_os_str().is_empty() => shown(short),
        _ => shown(&path),
    })
}

/// A file as a mention; any other URI as it is.
fn mention(uri: &str, cwd: &Path) -> String {
    file_path(uri, cwd).map_or_else(|| uri.to_owned(), |path| link(&path))
}

fn shown(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

fn link(target: &str) -> String {
    if target.chars().any(char::is_whitespace) {
        format!("`{target}`")
    } else {
        format!("@{target}")
    }
}

/// Text and links touch when one side already has whitespace there.
fn join(message: &mut String, piece: &str) {
    let space = |c: Option<char>| c.is_some_and(char::is_whitespace);
    if !message.is_empty()
        && !piece.is_empty()
        && !space(message.chars().next_back())
        && !space(piece.chars().next())
    {
        message.push(' ');
    }
    message.push_str(piece);
}

fn embedded(message: &mut String, target: &str, text: &str) {
    let mut end = text.len().min(LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let kept = &text[..end];
    let fence = "`".repeat((longest_backticks(kept) + 1).max(3));
    message.push_str(target);
    message.push('\n');
    message.push_str(&fence);
    message.push('\n');
    message.push_str(kept);
    if !kept.ends_with('\n') {
        message.push('\n');
    }
    message.push_str(&fence);
    if end < text.len() {
        message.push_str("\n(the text was cut after 256 KB, the rest is in the file)");
    }
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

fn picture(data: &str) -> Result<Vec<u8>, String> {
    let mut padded = data.to_owned();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let bytes = STANDARD
        .decode(padded.as_bytes())
        .map_err(|_| "the picture is not valid base64".to_owned())?;
    if bytes.is_empty() {
        return Err("the picture is empty".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        AudioContent, BlobResourceContents, EmbeddedResource, ImageContent, ResourceLink,
        TextContent, TextResourceContents,
    };

    fn text(text: &str) -> ContentBlock {
        ContentBlock::Text(TextContent::new(text))
    }

    fn file_link(path: &Path) -> ContentBlock {
        ContentBlock::ResourceLink(ResourceLink::new("f", uri(path)))
    }

    fn file_resource(path: &Path, text: &str) -> ContentBlock {
        ContentBlock::Resource(EmbeddedResource::new(
            EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                text,
                uri(path),
            )),
        ))
    }

    fn blob_resource(path: &Path, mime: Option<&str>, blob: &str) -> ContentBlock {
        let contents =
            BlobResourceContents::new(blob, uri(path)).mime_type(mime.map(str::to_owned));
        ContentBlock::Resource(EmbeddedResource::new(
            EmbeddedResourceResource::BlobResourceContents(contents),
        ))
    }

    fn image(data: &str) -> ContentBlock {
        ContentBlock::Image(ImageContent::new(data, "image/png"))
    }

    fn uri(path: &Path) -> String {
        Url::from_file_path(path).unwrap().to_string()
    }

    fn shown(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn text_is_kept_as_it_is() {
        let p = prompt(&[text("look at\nthis")], Path::new("/")).unwrap();
        assert_eq!(p.message, "look at\nthis");
        assert!(p.images.is_empty());
    }

    #[test]
    fn a_file_link_inside_cwd_is_short_and_mentioned_with_at() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("a.txt");
        let p = prompt(&[file_link(&file)], dir.path()).unwrap();
        assert_eq!(p.message, "@sub/a.txt");
    }

    #[test]
    fn a_link_with_percent_20_becomes_a_path_in_backticks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my file.txt");
        assert!(uri(&file).contains("%20"));
        let p = prompt(&[text("see"), file_link(&file)], dir.path()).unwrap();
        assert_eq!(p.message, "see `my file.txt`");
    }

    #[test]
    fn a_file_next_to_cwd_with_the_same_prefix_is_shown_in_full() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("a").join("b");
        let outside = dir.path().join("a").join("bc").join("x.txt");
        let p = prompt(&[file_link(&outside)], &cwd).unwrap();
        assert_eq!(p.message, format!("@{}", shown(&outside)));
        let p = prompt(&[file_link(&cwd.join("x.txt"))], &cwd).unwrap();
        assert_eq!(p.message, "@x.txt");
    }

    #[test]
    fn a_link_that_is_not_a_file_shows_its_uri() {
        let link = |uri: &str| ContentBlock::ResourceLink(ResourceLink::new("a", uri));
        let p = prompt(&[link("https://example.com/a.md")], Path::new("/")).unwrap();
        assert_eq!(p.message, "https://example.com/a.md");
        let p = prompt(
            &[text("see"), link("https://example.com/a.md")],
            Path::new("/"),
        )
        .unwrap();
        assert_eq!(p.message, "see https://example.com/a.md");
    }

    #[test]
    fn text_and_links_are_joined_into_one_sentence() {
        let dir = tempfile::tempdir().unwrap();
        let p = prompt(
            &[
                text("look at "),
                file_link(&dir.path().join("a.txt")),
                text(" please"),
            ],
            dir.path(),
        )
        .unwrap();
        assert_eq!(p.message, "look at @a.txt please");
    }

    #[test]
    fn a_space_is_added_when_neither_side_has_whitespace() {
        let dir = tempfile::tempdir().unwrap();
        let p = prompt(
            &[
                text("look at"),
                file_link(&dir.path().join("a.txt")),
                file_link(&dir.path().join("b.txt")),
                text("please"),
            ],
            dir.path(),
        )
        .unwrap();
        assert_eq!(p.message, "look at @a.txt @b.txt please");
    }

    #[test]
    fn a_resource_with_text_stands_alone_in_a_fence() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let p = prompt(
            &[
                text("hi"),
                file_resource(&file, "fn main() {}"),
                text("there"),
            ],
            dir.path(),
        )
        .unwrap();
        assert_eq!(p.message, "hi\n\na.txt\n```\nfn main() {}\n```\n\nthere");
    }

    #[test]
    fn a_resource_keeps_a_text_that_ends_with_a_newline() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let p = prompt(&[file_resource(&file, "x\n")], dir.path()).unwrap();
        assert_eq!(p.message, "a.txt\n```\nx\n```");
    }

    #[test]
    fn the_fence_is_longer_than_any_run_of_backticks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let p = prompt(&[file_resource(&file, "```\na ` b")], dir.path()).unwrap();
        assert_eq!(p.message, "a.txt\n````\n```\na ` b\n````");
    }

    #[test]
    fn a_resource_is_cut_at_256_kb_on_a_character_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let text = format!("{}y", "€".repeat(LIMIT / 3 + 1));
        let p = prompt(&[file_resource(&file, &text)], dir.path()).unwrap();
        assert!(p.message.contains(&"€".repeat(LIMIT / 3)));
        assert!(!p.message.contains('y'));
        assert!(p.message.ends_with("the rest is in the file)"));
    }

    #[test]
    fn an_image_is_decoded_with_or_without_padding() {
        let dir = tempfile::tempdir().unwrap();
        let p = prompt(&[image("aGVsbG8="), image("aGVsbG8")], dir.path()).unwrap();
        assert_eq!(p.images, [b"hello".to_vec(), b"hello".to_vec()]);
        assert_eq!(p.message, "");
    }

    #[test]
    fn bad_base64_is_an_error_without_the_data() {
        let err = prompt(&[image("%%%secret")], Path::new("/")).unwrap_err();
        assert!(err.contains("base64"), "{err}");
        assert!(!err.contains("secret"));
    }

    #[test]
    fn an_empty_picture_is_an_error() {
        let err = prompt(&[image("")], Path::new("/")).unwrap_err();
        assert_eq!(err, "the picture is empty");
    }

    #[test]
    fn a_blob_resource_is_a_picture_or_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.bin");
        let p = prompt(
            &[blob_resource(&file, Some("image/png"), "aGVsbG8")],
            dir.path(),
        )
        .unwrap();
        assert_eq!(p.images, [b"hello".to_vec()]);
        assert_eq!(p.message, "");
        let p = prompt(&[blob_resource(&file, None, "aGVsbG8=")], dir.path()).unwrap();
        assert_eq!(p.message, "@a.bin");
        assert!(p.images.is_empty());
    }

    #[test]
    fn audio_cannot_be_read() {
        let block = ContentBlock::Audio(AudioContent::new("", "audio/wav"));
        let err = prompt(&[block], Path::new("/")).unwrap_err();
        assert_eq!(err, "evo cannot read audio");
    }

    #[test]
    fn nothing_but_whitespace_is_an_error_unless_there_is_a_picture() {
        let empty = "the message is empty".to_owned();
        assert_eq!(prompt(&[], Path::new("/")), Err(empty.clone()));
        assert_eq!(prompt(&[text(" \n")], Path::new("/")), Err(empty));
        let p = prompt(&[image("aGVsbG8="), text(" ")], Path::new("/")).unwrap();
        assert_eq!(p.images.len(), 1);
        assert_eq!(p.message, "");
    }

    #[test]
    fn the_message_is_trimmed_at_the_end_only() {
        let p = prompt(&[text("  hi  \n")], Path::new("/")).unwrap();
        assert_eq!(p.message, "  hi");
    }

    #[test]
    fn a_resource_starting_with_a_slash_does_not_look_like_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("b");
        let file = dir.path().join("a.txt");
        let full = shown(&file);
        let see = if full.starts_with('/') { "See " } else { "" };
        let p = prompt(&[file_resource(&file, "body")], &cwd).unwrap();
        assert_eq!(p.message, format!("{see}{full}\n```\nbody\n```"));
        let p = prompt(&[file_link(&file), text("hi")], &cwd).unwrap();
        assert_eq!(p.message, format!("@{full} hi"));
        let link = ContentBlock::ResourceLink(ResourceLink::new("a", "/a/b/c.txt"));
        let p = prompt(&[link], &cwd).unwrap();
        assert_eq!(p.message, "See /a/b/c.txt");
    }

    #[test]
    fn a_slash_typed_by_the_person_stays() {
        let p = prompt(&[text("/help me")], Path::new("/")).unwrap();
        assert_eq!(p.message, "/help me");
    }
}
