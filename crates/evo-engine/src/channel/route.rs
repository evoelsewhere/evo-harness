//! Who answers a message in a channel (docs/features/evo-mates/spec.md,
//! FR-15, FR-16, FR-53): `@everyone`, then mentions, then the channel's
//! reply rule. Under `auto` a router model may pick; its answer is weighed
//! here, so the rule is testable without a model. A message with no mention
//! that follows a member's question goes to the members who asked (FR-72).

use evo_protocol::mesh::{ChannelMember, ChannelRole};

/// The confidence an `auto` pick needs (FR-53).
pub const CONFIDENCE: f64 = 0.6;

/// Why the members were picked; shown in the route line above the reply.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    /// `@everyone` in the message.
    EveryoneMentioned,
    /// The message mentions these members.
    Mentioned,
    /// The rule is `everyone`.
    Everyone,
    /// The rule is `lead`, or `auto` fell back to the lead (with why).
    Lead { fallback: Option<String> },
    /// The router picked one member.
    Router { confidence: f64 },
    /// The router said several members should answer.
    RouterSeveral { confidence: f64 },
    /// Nobody: the rule is `mentioned` and no one was mentioned.
    NeedsMention,
    /// Nobody: there is no lead to fall back to.
    NoLead,
    /// The message answers these members' questions (FR-72).
    Answer,
    /// The thread's mates (evo-mates-threads-board FR-4).
    Thread,
    /// The message names the lead, or asks for the work to be split (e2e bug B).
    LeadAsked,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// Mate ids, in member order.
    pub picked: Vec<String>,
    pub reason: Reason,
}

/// A router model's answer (FR-53): one member, or "several".
#[derive(Debug, Clone, PartialEq)]
pub struct RouterAnswer {
    pub pick: Option<String>,
    pub several: bool,
    pub confidence: f64,
}

fn fold(text: &str) -> String {
    text.to_lowercase()
}

/// The members `text` mentions (`@Name`, case-insensitive, names may hold
/// spaces: the longest member name after `@` wins), in member order, and
/// whether it says `@everyone` (or `@all`).
pub fn mentions(text: &str, members: &[ChannelMember]) -> (Vec<String>, bool) {
    let lower = fold(text);
    let mut found: Vec<&str> = Vec::new();
    let mut everyone = false;
    let mut by_length: Vec<&ChannelMember> = members.iter().collect();
    by_length.sort_by_key(|m| std::cmp::Reverse(m.name.chars().count()));
    for (at, _) in lower.match_indices('@') {
        // An `@` inside a word (an email address) is not a mention.
        if lower[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric())
        {
            continue;
        }
        let rest = &lower[at + 1..];
        let ends_word = |len: usize| {
            rest[len..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric())
        };
        if ["everyone", "all"]
            .iter()
            .any(|word| rest.starts_with(word) && ends_word(word.len()))
        {
            everyone = true;
            continue;
        }
        if let Some(member) = by_length.iter().find(|m| {
            let name = fold(m.name.trim());
            !name.is_empty() && rest.starts_with(&name) && ends_word(name.len())
        }) {
            if !found.contains(&member.mate_id.as_str()) {
                found.push(&member.mate_id);
            }
        }
    }
    let ordered = members
        .iter()
        .filter(|m| found.contains(&m.mate_id.as_str()))
        .map(|m| m.mate_id.clone())
        .collect();
    (ordered, everyone)
}

fn everyone_of(channel: &ChannelRole) -> Vec<String> {
    channel.members.iter().map(|m| m.mate_id.clone()).collect()
}

fn lead_of(channel: &ChannelRole, fallback: Option<String>) -> Route {
    let lead = channel
        .lead
        .clone()
        .filter(|lead| channel.members.iter().any(|m| &m.mate_id == lead));
    match lead {
        Some(lead) => Route {
            picked: vec![lead],
            reason: Reason::Lead { fallback },
        },
        None => Route {
            picked: Vec::new(),
            reason: Reason::NoLead,
        },
    }
}

/// Words that ask for the work to be split or coordinated (e2e bug B).
const COORDINATE: [&str; 14] = [
    "split",
    "splitting",
    "assign",
    "assignments",
    "divide up",
    "delegate",
    "coordinate",
    "distribute",
    "allocate",
    "break down",
    "hand out",
    "plan the work",
    "plan this",
    "make a plan",
];

/// Whether `name` stands in `lower` as a word of its own (no `@` needed).
fn names(lower: &str, name: &str) -> bool {
    let name = fold(name.trim());
    if name.is_empty() {
        return false;
    }
    lower.match_indices(&name).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '@')
            && !after.is_some_and(|c| c.is_alphanumeric())
    })
}

/// The lead alone, when a message with no `@` mention names the lead and no
/// other member, or asks for the work to be split, planned or assigned
/// (e2e bug B): the lead splits it; the members get it from the lead, not
/// twice. `None` when a mention or another rule decides.
pub fn asks_the_lead(text: &str, channel: &ChannelRole) -> Option<Route> {
    let (named, everyone) = mentions(text, &channel.members);
    if everyone || !named.is_empty() || channel.members.len() < 2 {
        return None;
    }
    let lead = channel.lead.as_deref()?;
    let lead_member = channel.members.iter().find(|m| m.mate_id == lead)?;
    let lower = fold(text);
    let names_lead = names(&lower, &lead_member.name);
    let names_other = channel
        .members
        .iter()
        .any(|m| m.mate_id != lead && names(&lower, &m.name));
    let coordinate = COORDINATE.iter().any(|word| names(&lower, word));
    let asked = if names_lead {
        !names_other || coordinate
    } else {
        coordinate && !names_other
    };
    asked.then(|| Route {
        picked: vec![lead.to_string()],
        reason: Reason::LeadAsked,
    })
}

/// The sentences of `text`: each ends at a line break, `?`, `!` or a `.`
/// followed by a space (so "1.5" stays whole), its end mark kept.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, n)| *n);
        let ends = match c {
            '\n' | '?' | '？' | '!' | '！' | '。' => true,
            '.' => next.is_none_or(char::is_whitespace),
            _ => false,
        };
        if ends {
            let end = at + c.len_utf8();
            out.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out.into_iter().filter(|s| !s.trim().is_empty()).collect()
}

fn is_question(sentence: &str) -> bool {
    sentence.contains('?') || sentence.contains('？')
}

/// Phrases that offer the person something without a "?" ("I can … if you'd
/// like"): an offer waits on the person like a question (e2e re-run 2, #1).
const OFFERS: [&str; 12] = [
    "if you'd like",
    "if you would like",
    "if you want",
    "shall i",
    "should i",
    "want me to",
    "would you like",
    "let me know if",
    "bạn có muốn",
    "có cần",
    "nhé?",
    "nếu bạn muốn",
];

/// Whether `sentence` offers the person something.
pub fn is_offer(sentence: &str) -> bool {
    let lower = fold(sentence);
    OFFERS.iter().any(|offer| lower.contains(offer))
}

/// Whether a member's reply asks the person something (FR-72): one of its
/// questions, or offers, mentions no member (a mention in a question asks
/// that member).
pub fn asks_the_person(text: &str, members: &[ChannelMember]) -> bool {
    sentences(text)
        .into_iter()
        .filter(|s| is_question(s) || is_offer(s))
        .any(|s| {
            let (named, everyone) = mentions(s, members);
            named.is_empty() && !everyone
        })
}

/// The members a member's reply asks something (FR-54): those it mentions
/// in a question, in member order. A mention anywhere else (thanks, a
/// greeting, a reference) only names them.
pub fn asked_in(text: &str, members: &[ChannelMember]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for sentence in sentences(text).into_iter().filter(|s| is_question(s)) {
        for id in mentions(sentence, members).0 {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }
    members
        .iter()
        .filter(|m| found.contains(&m.mate_id))
        .map(|m| m.mate_id.clone())
        .collect()
}

/// Who a message of the person answers (FR-72): with no mention, the
/// members whose last reply asked the person something (`asking`), in
/// member order; `None` when the message mentions someone or nobody asked.
pub fn answer_to(text: &str, channel: &ChannelRole, asking: &[String]) -> Option<Route> {
    let (named, everyone) = mentions(text, &channel.members);
    if everyone || !named.is_empty() {
        return None;
    }
    let picked: Vec<String> = channel
        .members
        .iter()
        .filter(|m| asking.contains(&m.mate_id))
        .map(|m| m.mate_id.clone())
        .collect();
    (!picked.is_empty()).then_some(Route {
        picked,
        reason: Reason::Answer,
    })
}

/// Whether `text` needs the router: no mention and the rule is `auto` with
/// more than one member.
pub fn needs_router(text: &str, channel: &ChannelRole) -> bool {
    let (named, everyone) = mentions(text, &channel.members);
    named.is_empty() && !everyone && channel.rule == "auto" && channel.members.len() > 1
}

/// Who answers `text`. `router` is the router's answer under `auto`: `None`
/// when there is no router, it failed or took too long (`router_error` says
/// which).
pub fn route(
    text: &str,
    channel: &ChannelRole,
    router: Option<RouterAnswer>,
    router_error: Option<&str>,
) -> Route {
    let (named, everyone) = mentions(text, &channel.members);
    if everyone {
        return Route {
            picked: everyone_of(channel),
            reason: Reason::EveryoneMentioned,
        };
    }
    if !named.is_empty() {
        return Route {
            picked: named,
            reason: Reason::Mentioned,
        };
    }
    match channel.rule.as_str() {
        "everyone" => Route {
            picked: everyone_of(channel),
            reason: Reason::Everyone,
        },
        "mentioned" => Route {
            picked: Vec::new(),
            reason: Reason::NeedsMention,
        },
        "lead" => lead_of(channel, None),
        _ => {
            if channel.members.len() == 1 {
                return Route {
                    picked: everyone_of(channel),
                    reason: Reason::Everyone,
                };
            }
            let Some(answer) = router else {
                return lead_of(
                    channel,
                    Some(router_error.unwrap_or("no router").to_string()),
                );
            };
            if answer.several && answer.confidence >= CONFIDENCE {
                return Route {
                    picked: everyone_of(channel),
                    reason: Reason::RouterSeveral {
                        confidence: answer.confidence,
                    },
                };
            }
            let known = answer
                .pick
                .filter(|pick| channel.members.iter().any(|m| &m.mate_id == pick));
            match known {
                Some(pick) if answer.confidence >= CONFIDENCE => Route {
                    picked: vec![pick],
                    reason: Reason::Router {
                        confidence: answer.confidence,
                    },
                },
                _ => lead_of(
                    channel,
                    Some(format!("router unsure ({:.2})", answer.confidence)),
                ),
            }
        }
    }
}

/// The route line above the reply (FR-53): who and why, in plain words.
pub fn line(route: &Route, channel: &ChannelRole) -> String {
    let name = |id: &str| {
        channel
            .members
            .iter()
            .find(|m| m.mate_id == id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let names = route
        .picked
        .iter()
        .map(|id| name(id))
        .collect::<Vec<_>>()
        .join(", ");
    match &route.reason {
        Reason::EveryoneMentioned => "Everyone, as you asked".into(),
        Reason::Mentioned => format!("{names}, as you mentioned"),
        Reason::Everyone => "Everyone answers in this channel".into(),
        Reason::Lead { fallback: None } => format!("{names}, the lead"),
        Reason::Lead {
            fallback: Some(why),
        } => format!("{names}, the lead ({why})"),
        Reason::Router { confidence } => format!("{names} · picked at {:.0}%", confidence * 100.0),
        Reason::RouterSeveral { confidence } => {
            format!("Everyone · picked at {:.0}%", confidence * 100.0)
        }
        Reason::NeedsMention => "Mention a mate with @ to get an answer in this channel".into(),
        Reason::NoLead => "This channel has no lead: mention a mate with @".into(),
        Reason::Answer => format!("{names}, who asked you"),
        Reason::Thread => format!("{names}, in this thread"),
        Reason::LeadAsked => format!("{names}, the lead, as you asked"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, name: &str) -> ChannelMember {
        ChannelMember {
            mate_id: id.into(),
            name: name.into(),
            role: format!("{name}'s role"),
            ..ChannelMember::default()
        }
    }

    fn channel(rule: &str) -> ChannelRole {
        ChannelRole {
            channel_id: "ch".into(),
            name: "Launch room".into(),
            rule: rule.into(),
            lead: Some("p".into()),
            members: vec![
                member("p", "Planner"),
                member("w", "Writer"),
                member("n", "New mate"),
            ],
            ..ChannelRole::default()
        }
    }

    fn sure(pick: &str, confidence: f64) -> Option<RouterAnswer> {
        Some(RouterAnswer {
            pick: Some(pick.into()),
            several: false,
            confidence,
        })
    }

    // e2e re-run 2, #1: an offer without "?" waits on the person.
    #[test]
    fn an_offer_asks_the_person() {
        let members = [ChannelMember {
            mate_id: "w".into(),
            name: "Writer".into(),
            ..ChannelMember::default()
        }];
        assert!(asks_the_person(
            "I can turn this into a checklist file if you'd like.",
            &members
        ));
        assert!(asks_the_person(
            "Let me know if you want the PDF too.",
            &members
        ));
        assert!(asks_the_person(
            "Mình có thể làm file checklist nếu bạn muốn.",
            &members
        ));
        assert!(!asks_the_person("Here is the plan.", &members));
        assert!(
            !asks_the_person("@Writer, want me to send it over?", &members),
            "an offer to a member"
        );
    }

    #[test]
    fn mentions_find_members_by_name() {
        let ch = channel("auto");
        assert_eq!(
            mentions("@writer draft it, @Planner check", &ch.members),
            (vec!["p".into(), "w".into()], false)
        );
        assert_eq!(
            mentions("ask @new mate please", &ch.members),
            (vec!["n".into()], false)
        );
        assert_eq!(
            mentions("mail me at x@writer.com", &ch.members),
            (vec![], false)
        );
        assert_eq!(
            mentions("@writers unite", &ch.members),
            (vec![], false),
            "a longer word is no mention"
        );
        assert_eq!(mentions("@everyone hi", &ch.members), (vec![], true));
        assert_eq!(mentions("@all hi", &ch.members), (vec![], true));
    }

    #[test]
    fn mentions_and_everyone_come_before_the_rule() {
        for rule in ["auto", "lead", "everyone", "mentioned"] {
            let ch = channel(rule);
            assert_eq!(
                route("@Writer go", &ch, None, None),
                Route {
                    picked: vec!["w".into()],
                    reason: Reason::Mentioned
                }
            );
            assert_eq!(
                route("@everyone go", &ch, None, None).picked,
                ["p", "w", "n"]
            );
        }
    }

    #[test]
    fn each_rule_without_a_mention() {
        assert_eq!(
            route("go", &channel("everyone"), None, None).picked,
            ["p", "w", "n"]
        );
        assert_eq!(
            route("go", &channel("lead"), None, None),
            Route {
                picked: vec!["p".into()],
                reason: Reason::Lead { fallback: None }
            }
        );
        assert_eq!(
            route("go", &channel("mentioned"), None, None),
            Route {
                picked: vec![],
                reason: Reason::NeedsMention
            }
        );
        let no_lead = ChannelRole {
            lead: None,
            ..channel("lead")
        };
        assert_eq!(route("go", &no_lead, None, None).reason, Reason::NoLead);
    }

    #[test]
    fn auto_takes_a_sure_pick_else_the_lead() {
        let ch = channel("auto");
        assert!(needs_router("go", &ch));
        assert!(!needs_router("@Writer go", &ch));
        assert_eq!(
            route("go", &ch, sure("w", 0.8), None),
            Route {
                picked: vec!["w".into()],
                reason: Reason::Router { confidence: 0.8 }
            }
        );
        assert_eq!(
            route("go", &ch, sure("w", 0.6), None).picked,
            ["w"],
            "0.6 is enough"
        );
        assert_eq!(
            route("go", &ch, sure("w", 0.59), None).picked,
            ["p"],
            "below 0.6: the lead"
        );
        assert_eq!(
            route("go", &ch, sure("ghost", 0.9), None).picked,
            ["p"],
            "an unknown pick: the lead"
        );
        let several = Some(RouterAnswer {
            pick: None,
            several: true,
            confidence: 0.7,
        });
        assert_eq!(route("go", &ch, several, None).picked, ["p", "w", "n"]);
        let timeout = route("go", &ch, None, Some("no answer in 6 s"));
        assert_eq!(
            timeout,
            Route {
                picked: vec!["p".into()],
                reason: Reason::Lead {
                    fallback: Some("no answer in 6 s".into())
                }
            }
        );
        assert_eq!(
            route("go", &ch, None, None).reason,
            Reason::Lead {
                fallback: Some("no router".into())
            }
        );
    }

    #[test]
    fn a_single_member_answers_everything() {
        let ch = ChannelRole {
            members: vec![member("w", "Writer")],
            ..channel("auto")
        };
        assert!(!needs_router("go", &ch));
        assert_eq!(route("go", &ch, None, None).picked, ["w"]);
    }

    #[test]
    fn route_lines_read_plainly() {
        let ch = channel("auto");
        assert_eq!(
            line(&route("go", &ch, sure("w", 0.82), None), &ch),
            "Writer · picked at 82%"
        );
        assert_eq!(
            line(&route("@Writer @Planner", &ch, None, None), &ch),
            "Planner, Writer, as you mentioned"
        );
        assert_eq!(
            line(&route("go", &ch, None, None), &ch),
            "Planner, the lead (no router)"
        );
    }

    // FR-72: a reply without a mention goes to the mates whose last word
    // asked the person something, before any rule or router.
    #[test]
    fn a_reply_goes_to_the_mates_who_asked() {
        for rule in ["auto", "lead", "everyone", "mentioned"] {
            let ch = channel(rule);
            let asking = vec!["n".to_string(), "w".to_string()];
            assert_eq!(
                answer_to("use your guesses", &ch, &asking),
                Some(Route {
                    picked: vec!["w".into(), "n".into()],
                    reason: Reason::Answer
                })
            );
            assert_eq!(answer_to("@Planner you decide", &ch, &asking), None);
            assert_eq!(answer_to("@everyone go", &ch, &asking), None);
            assert_eq!(answer_to("go", &ch, &[]), None);
            assert_eq!(answer_to("go", &ch, &["ghost".to_string()]), None);
        }
        let ch = channel("auto");
        assert_eq!(
            line(&answer_to("yes", &ch, &["w".to_string()]).unwrap(), &ch),
            "Writer, who asked you"
        );
    }

    #[test]
    fn a_question_to_the_person_is_one_that_mentions_no_member() {
        let ch = channel("auto");
        assert!(asks_the_person(
            "Which district? (I assume Thu Duc)",
            &ch.members
        ));
        assert!(asks_the_person("Giá bán bao nhiêu？", &ch.members));
        assert!(!asks_the_person("Here is the draft.", &ch.members));
        assert!(!asks_the_person(
            "@Writer can you check the copy?",
            &ch.members
        ));
        // A mention elsewhere does not hide a question to the person.
        assert!(asks_the_person(
            "I will use @Planner's table. Do you agree?",
            &ch.members
        ));
    }

    // FR-54: a mention in a mate's reply asks that member only from a
    // question; thanks, greetings and references wake nobody.
    #[test]
    fn a_mate_asks_the_members_it_mentions_in_a_question() {
        let ch = channel("auto");
        let asked = |text: &str| asked_in(text, &ch.members);
        assert_eq!(asked("@Writer can you draft the intro?"), ["w"]);
        assert_eq!(asked("Thanks @Writer. @Planner, which date?"), ["p"]);
        assert_eq!(asked("@Writer, @New mate: có số Q3 chưa？"), ["w", "n"]);
        assert!(asked("Cảm ơn @Writer, em đã ghi nhận.").is_empty());
        assert!(asked("Chào @Writer, mình là Planner.").is_empty());
        assert!(asked("@Planner làm lead nhóm.").is_empty());
        assert!(
            asked("Em sẽ dùng bảng của @Planner. Anh đồng ý không?").is_empty(),
            "the question is the person's"
        );
        assert!(asked("Version 1.5 by @Writer is out").is_empty());
        assert!(
            asked("@Writer, @Planner: anh Hùng đã giao việc.\n- **@Writer:** soạn bản tóm tắt")
                .is_empty(),
            "a status for everyone asks nobody"
        );
    }
}
