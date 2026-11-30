//! Meetings and their transcripts (FR-5).

use serde_json::{json, Value};

use super::{odata, opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

/// The longest transcript text returned.
const MAX_TRANSCRIPT: usize = 200_000;

pub const TOOLS: &[Tool] = &[
    Tool { name: "list_meetings", app: "meetings", write: false, scopes: &[&["Calendars.Read"]], description: "The person's Teams meetings in a time window (default: the past 7 days and the next 7), with their join links.", params: &[opt("start", "string", "Window start, ISO 8601 (UTC)."), opt("end", "string", "Window end, ISO 8601 (UTC).")], list: true },
    Tool { name: "list_transcripts", app: "meetings", write: false, scopes: &[&["OnlineMeetingTranscript.Read.All"]], description: "Transcripts of a meeting, found by its join link (from list_meetings); without one, transcripts of meetings the person organised.", params: &[opt("join_url", "string", "The meeting's join link.")], list: false },
    Tool { name: "read_transcript", app: "meetings", write: false, scopes: &[&["OnlineMeetingTranscript.Read.All"]], description: "A meeting transcript as speaker: text lines.", params: &[req("meeting_id", "string", "The meeting id (from list_transcripts)."), req("transcript_id", "string", "The transcript id (from list_transcripts).")], list: false },
];

/// `start`/`end` or now ± 7 days, as Graph's `yyyy-mm-ddThh:mm:ssZ`.
pub fn window(a: &Args<'_>, back_days: i64, ahead_days: i64) -> (String, String) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let start = a
        .opt("start")
        .map(str::to_string)
        .unwrap_or_else(|| iso(now - back_days * 86_400));
    let end = a
        .opt("end")
        .map(str::to_string)
        .unwrap_or_else(|| iso(now + ahead_days * 86_400));
    (start, end)
}

/// Seconds since 1970 as `yyyy-mm-ddThh:mm:ssZ` (UTC).
pub fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// A WebVTT transcript as `Speaker: text` lines.
pub fn vtt_to_text(vtt: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in vtt.lines().map(str::trim) {
        // Cue ids look like `5ab3c…/12-0`.
        let cue_id = line.len() >= 8
            && line.contains(['-', '/'])
            && line
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == '-' || c == '/');
        if line.is_empty() || line == "WEBVTT" || line.contains("-->") || cue_id {
            continue;
        }
        if let Some(rest) = line.strip_prefix("<v ") {
            let (speaker, text) = rest.split_once('>').unwrap_or(("", rest));
            let text = text.trim_end_matches("</v>").trim();
            match out.last_mut() {
                Some(last) if last_speaker(last) == speaker => {
                    last.push(' ');
                    last.push_str(text);
                }
                _ => out.push(format!("{speaker}: {text}")),
            }
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

fn last_speaker(line: &str) -> &str {
    line.split_once(": ").map(|(s, _)| s).unwrap_or("")
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "list_meetings" => {
            let (start, end) = window(a, 7, 7);
            let query = vec![
                ("startDateTime", start),
                ("endDateTime", end),
                (
                    "$select",
                    "subject,start,end,isOnlineMeeting,onlineMeeting,organizer".to_string(),
                ),
                ("$orderby", "start/dateTime".to_string()),
            ];
            let page = g
                .page(
                    "/me/calendarView",
                    query,
                    Some(a.page_size()),
                    a.next(),
                    &[],
                )
                .await?;
            let mut result = page_result(page, |e| {
                json!({
                    "subject": s(e, "/subject"),
                    "start": s(e, "/start/dateTime"),
                    "end": s(e, "/end/dateTime"),
                    "organizer": s(e, "/organizer/emailAddress/name"),
                    "joinUrl": s(e, "/onlineMeeting/joinUrl"),
                    "online": s(e, "/isOnlineMeeting"),
                })
            });
            if let Some(items) = result["items"].as_array_mut() {
                items.retain(|i| i["online"] == json!(true));
                result["count"] = json!(items.len());
            }
            Ok(result)
        }
        "list_transcripts" => {
            let transcript = |t: &Value| json!({"meetingId": s(t, "/meetingId"), "transcriptId": s(t, "/id"), "created": s(t, "/createdDateTime")});
            if let Some(url) = a.opt("join_url") {
                let found = g
                    .get(
                        "/me/onlineMeetings",
                        &[("$filter", format!("JoinWebUrl eq '{}'", odata(url)))],
                    )
                    .await?;
                let meeting = found
                    .pointer("/value/0/id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| GraphError::NotFound("no meeting with this join link".into()))?
                    .to_string();
                let v = g
                    .get(
                        &format!("/me/onlineMeetings/{}/transcripts", seg(&meeting)),
                        &[],
                    )
                    .await?;
                let items: Vec<Value> = v["value"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(|t| {
                        let mut out = transcript(t);
                        out["meetingId"] = json!(meeting);
                        out
                    })
                    .collect();
                return Ok(json!({"count": items.len(), "items": items}));
            }
            let me = g.get("/me", &[("$select", "id".into())]).await?;
            let id = me["id"].as_str().unwrap_or("").to_string();
            let path = format!(
                "/users/{}/onlineMeetings/getAllTranscripts(meetingOrganizerUserId='{}')",
                seg(&id),
                seg(&odata(&id))
            );
            let v = g.get(&path, &[]).await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(transcript)
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "read_transcript" => {
            let path = format!(
                "/me/onlineMeetings/{}/transcripts/{}/content",
                seg(a.str("meeting_id")?),
                seg(a.str("transcript_id")?)
            );
            let vtt = g.text(&path, &[("$format", "text/vtt".into())]).await?;
            let mut text = vtt_to_text(&vtt);
            let cut = text.len() > MAX_TRANSCRIPT;
            if cut {
                let mut end = MAX_TRANSCRIPT;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
            }
            Ok(json!({"text": text, "cut": cut}))
        }
        _ => Err(unknown(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft365::fake::Response;
    use crate::microsoft365::tools::testing::call;

    #[test]
    fn dates_and_transcripts() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_764_460_800), "2025-11-30T00:00:00Z");
        let vtt = "WEBVTT\n\n0a1b/2-3\n00:00:01.000 --> 00:00:03.000\n<v An>Hello team.</v>\n\n00:00:03.000 --> 00:00:04.000\n<v An>Ready?</v>\n<v Binh>Yes.</v>";
        assert_eq!(vtt_to_text(vtt), "An: Hello team. Ready?\nBinh: Yes.");
    }

    #[tokio::test]
    async fn transcripts_by_join_link() {
        let (found, hits, _) = call(
            "list_transcripts",
            json!({"join_url": "https://teams/x'y"}),
            |r| {
                if r.path_only().ends_with("/transcripts") {
                    Response::json(
                        200,
                        json!({"value": [{"id": "t1", "createdDateTime": "2026-11-30"}]}),
                    )
                } else {
                    Response::json(200, json!({"value": [{"id": "MSo1"}]}))
                }
            },
        )
        .await;
        let found = found.unwrap();
        assert_eq!(found["items"][0]["meetingId"], "MSo1");
        assert_eq!(found["items"][0]["transcriptId"], "t1");
        assert_eq!(
            hits[0].query()["$filter"],
            "JoinWebUrl eq 'https://teams/x''y'"
        );
        let (only_online, _, _) = call("list_meetings", json!({}), |_| {
            Response::json(200, json!({"value": [{"subject": "Sync", "isOnlineMeeting": true, "onlineMeeting": {"joinUrl": "j"}}, {"subject": "Lunch", "isOnlineMeeting": false}]}))
        })
        .await;
        let only_online = only_online.unwrap();
        assert_eq!(only_online["count"], 1);
        assert_eq!(only_online["items"][0]["joinUrl"], "j");
    }
}
