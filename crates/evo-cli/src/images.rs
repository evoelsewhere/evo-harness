//! Pictures in a message: `@shot.png`, or `evo run --image shot.png`.

use std::path::{Path, PathBuf};

use evo_tools::image_processing::{
    detect_image_mime, get_image_dimensions, process_image, ImageProcessingOptions, OutputFormat,
    INLINE_IMAGE_MAX_SIDE, RPC_IMAGE_MAX_BYTES, RPC_IMAGE_MAX_PIXELS,
};
use serde_json::{json, Value};

use crate::engine::Engine;
use crate::{text, ui};

/// The engine takes four pictures, of 512 KiB together.
const MOST: usize = 4;
const MOST_BYTES: usize = 512 * 1024;
/// So long may the text be beside them.
const MAX_TEXT_BYTES: usize = 32 * 1024;

/// The pictures `message` names with `@`.
fn named(message: &str, folder: &Path) -> Vec<PathBuf> {
    let known = |path: &Path| {
        let end = path.extension().and_then(|end| end.to_str());
        end.is_some_and(|end| {
            ["png", "jpg", "jpeg", "gif", "webp"].contains(&end.to_lowercase().as_str())
        })
    };
    message
        .split_whitespace()
        .filter_map(|word| word.strip_prefix('@'))
        .map(|name| folder.join(name.trim_end_matches([',', '.', ';', ':', '?', '!', ')'])))
        .filter(|path| known(path) && path.is_file())
        .collect()
}

fn block(path: &Path, room: usize) -> Result<(Value, usize), String> {
    let shown = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|error| format!("{shown}: {error}"))?;
    fit(&shown, bytes, room)
}

/// A picture as the engine takes it: PNG or JPEG of at most `room` bytes.
fn fit(shown: &str, bytes: Vec<u8>, room: usize) -> Result<(Value, usize), String> {
    let mime = detect_image_mime(&bytes).ok_or_else(|| format!("{shown} is not a picture"))?;
    let (width, height) =
        get_image_dimensions(&bytes).map_err(|error| format!("{shown}: {error}"))?;
    let room = room.min(RPC_IMAGE_MAX_BYTES);
    let fits = matches!(mime, "image/png" | "image/jpeg")
        && bytes.len() <= room
        && width.max(height) <= INLINE_IMAGE_MAX_SIDE
        && u64::from(width) * u64::from(height) <= RPC_IMAGE_MAX_PIXELS;
    let made = |mime: &str, bytes: Vec<u8>| {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let block = json!({ "type": "image", "mimeType": mime, "data": data });
        (block, bytes.len())
    };
    if fits {
        return Ok(made(mime, bytes));
    }
    // Smaller until it fits; text in a screenshot stays readable the longest
    // in the larger ones.
    for (side, quality) in [(1920, 80), (1600, 75), (1280, 70), (1024, 60), (768, 50)] {
        let options = ImageProcessingOptions {
            max_width: Some(side),
            max_height: Some(side),
            format: Some(OutputFormat::Jpeg { quality }),
            strip_exif: true,
        };
        let smaller =
            process_image(&bytes, options).map_err(|error| format!("{shown}: {error}"))?;
        if smaller.len() <= room {
            return Ok(made("image/jpeg", smaller));
        }
    }
    Err(format!("{shown} is too large to send"))
}

/// The `prompt` command for `message`, with its pictures when the model can
/// see. `more` are pictures that must go with it.
pub async fn prompt(
    engine: &mut Engine,
    message: &str,
    folder: &Path,
    more: &[PathBuf],
) -> Result<Value, String> {
    let plain = json!({ "type": "prompt", "message": message });
    let mut paths = more.to_vec();
    if !message.starts_with('/') {
        paths.extend(named(message, folder));
    }
    if paths.is_empty() {
        return Ok(plain);
    }
    if let Some(problem) = problem(engine, message, paths.len()).await? {
        if !more.is_empty() {
            return Err(problem);
        }
        ui::warn(&format!("{problem}: only the names were sent"));
        return Ok(plain);
    }
    let count = paths.len();
    let blocks = tokio::task::spawn_blocking(move || {
        let mut blocks = Vec::new();
        for path in &paths {
            let (block, _) = block(path, MOST_BYTES / count)?;
            blocks.push(block);
        }
        Ok::<_, String>(blocks)
    });
    Ok(command(
        message,
        blocks.await.map_err(|error| error.to_string())??,
    ))
}

/// The `prompt` command for `message` with `pictures` that are not files here.
pub async fn prompt_with(
    engine: &mut Engine,
    message: &str,
    pictures: Vec<Vec<u8>>,
) -> Result<Value, String> {
    if pictures.is_empty() {
        return Ok(json!({ "type": "prompt", "message": message }));
    }
    let count = pictures.len();
    if let Some(problem) = problem(engine, message, count).await? {
        return Err(problem);
    }
    let blocks = tokio::task::spawn_blocking(move || {
        pictures
            .into_iter()
            .map(|bytes| fit("the picture", bytes, MOST_BYTES / count).map(|(block, _)| block))
            .collect::<Result<Vec<_>, _>>()
    });
    Ok(command(
        message,
        blocks.await.map_err(|error| error.to_string())??,
    ))
}

fn command(message: &str, mut blocks: Vec<Value>) -> Value {
    if !message.trim().is_empty() {
        blocks.insert(0, json!({ "type": "text", "text": message }));
    }
    json!({ "type": "prompt", "contentBlocks": blocks })
}

/// Why `count` pictures cannot go with `message` to the model.
async fn problem(
    engine: &mut Engine,
    message: &str,
    count: usize,
) -> Result<Option<String>, String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let models = engine
        .request(json!({ "type": "get_available_models" }))
        .await?;
    let models = models["models"].as_array().into_iter().flatten();
    let sees = models
        .filter(|model| model["id"] == state["modelId"] && model["provider"] == state["provider"])
        .any(|model| {
            let input = model["input"].as_array();
            input.is_some_and(|kinds| kinds.iter().any(|kind| kind == "image"))
        });
    Ok(if !sees {
        let name = text::clean(state["modelId"].as_str().unwrap_or("the model"));
        Some(format!("{name} cannot see pictures"))
    } else if count > MOST {
        Some(format!("a message can have {MOST} pictures"))
    } else if message.len() > MAX_TEXT_BYTES {
        Some("the message is too long to send with pictures".to_string())
    } else {
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_that_are_there_are_named() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.txt", "c.JPG"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let found = named("see @a.png, @b.txt @none.png and @c.JPG. a.png", dir.path());
        assert_eq!(found, [dir.path().join("a.png"), dir.path().join("c.JPG")]);
    }

    #[test]
    fn a_file_that_is_no_picture_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        std::fs::write(&path, "no").unwrap();
        assert!(block(&path, MOST_BYTES)
            .unwrap_err()
            .contains("not a picture"));
    }
}
