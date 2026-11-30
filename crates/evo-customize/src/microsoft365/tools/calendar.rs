//! Outlook Calendar (FR-5): events and free times; creating, changing and
//! answering events always ask (FR-7).

use serde_json::{json, Map, Value};

use super::meetings::window;
use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

const ZONE: &str = "Time zone of start and end (an IANA or Windows name; default UTC).";

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_events",
        app: "calendar",
        write: false,
        scopes: &[&["Calendars.Read"]],
        description: "Calendar events in a window (default: now to 7 days ahead), in time order.",
        params: &[
            opt("start", "string", "Window start, ISO 8601 (UTC)."),
            opt("end", "string", "Window end, ISO 8601 (UTC)."),
        ],
        list: true,
    },
    Tool {
        name: "free_busy",
        app: "calendar",
        write: false,
        scopes: &[&["Calendars.Read"]],
        description: "When people are free or busy in a window, in 30-minute steps.",
        params: &[
            req(
                "emails",
                "array",
                "People's emails (the person's own too, to compare).",
            ),
            req("start", "string", "Window start, ISO 8601."),
            req("end", "string", "Window end, ISO 8601."),
            opt("time_zone", "string", ZONE),
        ],
        list: false,
    },
    Tool {
        name: "create_event",
        app: "calendar",
        write: true,
        scopes: &[&["Calendars.ReadWrite"]],
        description: "Create an event; attendees get an invitation.",
        params: &[
            req("subject", "string", "The title."),
            req("start", "string", "Start, ISO 8601 local to time_zone."),
            req("end", "string", "End, ISO 8601 local to time_zone."),
            opt("time_zone", "string", ZONE),
            opt("attendees", "array", "Attendees' emails."),
            opt("body", "string", "The description."),
            opt("location", "string", "Where."),
            opt("online", "boolean", "Make it a Teams meeting."),
        ],
        list: false,
    },
    Tool {
        name: "update_event",
        app: "calendar",
        write: true,
        scopes: &[&["Calendars.ReadWrite"]],
        description: "Change an event's title, time, place or description.",
        params: &[
            req("event_id", "string", "The event's id (from list_events)."),
            opt("subject", "string", "New title."),
            opt("start", "string", "New start."),
            opt("end", "string", "New end."),
            opt("time_zone", "string", ZONE),
            opt("body", "string", "New description."),
            opt("location", "string", "New place."),
        ],
        list: false,
    },
    Tool {
        name: "respond_event",
        app: "calendar",
        write: true,
        scopes: &[&["Calendars.ReadWrite"]],
        description: "Accept, decline or tentatively accept an invitation; the organiser is told.",
        params: &[
            req("event_id", "string", "The event's id."),
            req("response", "string", "accept, decline or tentative."),
            opt("comment", "string", "A note to the organiser."),
        ],
        list: false,
    },
];

fn when(time: &str, zone: &str) -> Value {
    json!({"dateTime": time, "timeZone": zone})
}

fn fields(a: &Args<'_>) -> Map<String, Value> {
    let zone = a.opt("time_zone").unwrap_or("UTC");
    let mut out = Map::new();
    if let Some(v) = a.opt("subject") {
        out.insert("subject".into(), json!(v));
    }
    if let Some(v) = a.opt("start") {
        out.insert("start".into(), when(v, zone));
    }
    if let Some(v) = a.opt("end") {
        out.insert("end".into(), when(v, zone));
    }
    if let Some(v) = a.opt("body") {
        out.insert("body".into(), json!({"contentType": "text", "content": v}));
    }
    if let Some(v) = a.opt("location") {
        out.insert("location".into(), json!({"displayName": v}));
    }
    out
}

fn event(e: &Value) -> Value {
    json!({
        "id": s(e, "/id"),
        "subject": s(e, "/subject"),
        "start": s(e, "/start/dateTime"),
        "end": s(e, "/end/dateTime"),
        "zone": s(e, "/start/timeZone"),
        "location": s(e, "/location/displayName"),
        "organizer": s(e, "/organizer/emailAddress/address"),
        "attendees": e["attendees"].as_array().map(|l| l.iter().map(|x| s(x, "/emailAddress/address")).collect::<Vec<_>>()).unwrap_or_default(),
        "joinUrl": s(e, "/onlineMeeting/joinUrl"),
        "webLink": s(e, "/webLink"),
    })
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "list_events" => {
            let (start, end) = window(a, 0, 7);
            let query = vec![
                ("startDateTime", start),
                ("endDateTime", end),
                (
                    "$select",
                    "id,subject,start,end,location,organizer,attendees,onlineMeeting,webLink"
                        .to_string(),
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
            Ok(page_result(page, event))
        }
        "free_busy" => {
            let emails = a.list("emails");
            if emails.is_empty() {
                return Err(GraphError::Invalid(
                    "`emails` needs at least one email".into(),
                ));
            }
            let zone = a.opt("time_zone").unwrap_or("UTC");
            let v = g
                .post(
                    "/me/calendar/getSchedule",
                    &json!({
                        "schedules": emails,
                        "startTime": when(a.str("start")?, zone),
                        "endTime": when(a.str("end")?, zone),
                        "availabilityViewInterval": 30,
                    }),
                )
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|x| {
                    json!({
                        "email": s(x, "/scheduleId"),
                        // One digit per 30 minutes: 0 free, 1 tentative, 2 busy, 3 away, 4 elsewhere.
                        "view": s(x, "/availabilityView"),
                        "busy": x["scheduleItems"].as_array().map(|l| l.iter().map(|i| json!({"status": s(i, "/status"), "start": s(i, "/start/dateTime"), "end": s(i, "/end/dateTime")})).collect::<Vec<_>>()).unwrap_or_default(),
                    })
                })
                .collect();
            Ok(
                json!({"count": items.len(), "items": items, "step": "30 minutes; view digits: 0 free, 1 tentative, 2 busy, 3 away, 4 elsewhere"}),
            )
        }
        "create_event" => {
            a.str("subject")?;
            a.str("start")?;
            a.str("end")?;
            let mut body = fields(a);
            let attendees: Vec<Value> = a
                .list("attendees")
                .into_iter()
                .map(|e| json!({"emailAddress": {"address": e}, "type": "required"}))
                .collect();
            body.insert("attendees".into(), Value::Array(attendees));
            if a.bool("online") {
                body.insert("isOnlineMeeting".into(), json!(true));
                body.insert("onlineMeetingProvider".into(), json!("teamsForBusiness"));
            }
            Ok(
                json!({"created": true, "event": event(&g.post("/me/events", &Value::Object(body)).await?)}),
            )
        }
        "update_event" => {
            let body = fields(a);
            if body.is_empty() {
                return Err(GraphError::Invalid("nothing to change".into()));
            }
            let path = format!("/me/events/{}", seg(a.str("event_id")?));
            Ok(
                json!({"updated": true, "event": event(&g.patch(&path, &Value::Object(body), &[]).await?)}),
            )
        }
        "respond_event" => {
            let verb = match a.str("response")?.to_ascii_lowercase().as_str() {
                "accept" => "accept",
                "decline" => "decline",
                "tentative" | "tentativelyaccept" | "maybe" => "tentativelyAccept",
                other => {
                    return Err(GraphError::Invalid(format!(
                        "`response` is accept, decline or tentative, not {other}"
                    )))
                }
            };
            let path = format!("/me/events/{}/{verb}", seg(a.str("event_id")?));
            g.post(
                &path,
                &json!({"comment": a.opt("comment").unwrap_or(""), "sendResponse": true}),
            )
            .await?;
            Ok(json!({"responded": verb}))
        }
        _ => Err(unknown(name)),
    }
}

#[cfg(test)]
mod tests {
    use crate::microsoft365::fake::Response;
    use crate::microsoft365::tools::testing::call;
    use serde_json::json;

    #[tokio::test]
    async fn events_are_listed_created_and_answered() {
        let (_, hits, _) = call(
            "list_events",
            json!({"start": "2026-12-01T00:00:00Z", "end": "2026-12-02T00:00:00Z"}),
            |_| Response::json(200, json!({"value": []})),
        )
        .await;
        assert_eq!(hits[0].query()["startDateTime"], "2026-12-01T00:00:00Z");
        let (made, hits, _) = call("create_event", json!({"subject": "Sync", "start": "2026-12-01T09:00", "end": "2026-12-01T09:30", "time_zone": "Asia/Ho_Chi_Minh", "attendees": ["a@x.com"], "online": true}), |_| {
            Response::json(201, json!({"id": "e1", "subject": "Sync"}))
        })
        .await;
        assert_eq!(made.unwrap()["event"]["id"], "e1");
        let body: serde_json::Value = serde_json::from_str(&hits[0].text()).unwrap();
        assert_eq!(body["start"]["timeZone"], "Asia/Ho_Chi_Minh");
        assert_eq!(body["isOnlineMeeting"], true);
        let (_, hits, _) = call(
            "respond_event",
            json!({"event_id": "e1", "response": "tentative"}),
            |_| Response::json(202, json!({})),
        )
        .await;
        assert_eq!(hits[0].path_only(), "/v1.0/me/events/e1/tentativelyAccept");
        let (bad, hits, _) = call(
            "respond_event",
            json!({"event_id": "e1", "response": "ignore"}),
            |_| Response::json(202, json!({})),
        )
        .await;
        assert!(bad.is_err() && hits.is_empty());
    }
}
