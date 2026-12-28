use proptest::prelude::*;
use udm_core::version::*;
use udm_core::{BuildId, DeviceId};

fn build(n: u8) -> BuildId {
    BuildId([n; 32])
}

fn claim(fact: VersionFact, confidence: Confidence, contributor: Option<u8>, at: i64) -> VersionClaim {
    VersionClaim {
        build: build(1),
        fact,
        source: MetadataSource::Person,
        confidence,
        contributor: contributor.map(|n| DeviceId([n; 32])),
        recorded_unix: at,
    }
}

fn number(text: &str) -> VersionFact {
    VersionFact::Number(text.into())
}

fn relation(subject: u8, kind: RelationKind, object: u8, basis: RelationBasis) -> BuildRelation {
    BuildRelation { subject: build(subject), kind, object: build(object), basis, contributor: None, recorded_unix: 0 }
}

use RelationBasis::*;
use RelationKind::*;

#[test]
fn dates_convert_and_print() {
    let date = CalendarDate::new(2026, 12, 28).unwrap();
    assert_eq!(date.to_string(), "December 28, 2026");
    assert_eq!(CalendarDate::parse_iso(&date.iso()), Some(date));
    assert_eq!(date.to_unix(), 1_798_416_000);
    assert_eq!(CalendarDate::from_unix(1_798_416_000 + 86_399), Some(date));
    assert_eq!(CalendarDate::new(2026, 2, 29), None);
    assert!(CalendarDate::new(2028, 2, 29).is_some());
    assert_eq!(CalendarDate::parse_iso("2026-13-01"), None);
    assert!(postcard::from_bytes::<CalendarDate>(&postcard::to_stdvec(&(2026u16, 2u8, 31u8)).unwrap()).is_err());
}

#[test]
fn an_unknown_version_is_never_given_a_name() {
    assert_eq!(describe(build(1), &[]).title(), None);
    let guess = VersionFact::ReleaseDate(CalendarDate::new(2026, 12, 28).unwrap());
    let only_timestamps = describe(build(1), &[claim(guess.clone(), Confidence::Estimate, None, 0)]);
    assert_eq!(only_timestamps.title(), None);
    let detected = describe(build(1), &[claim(guess, Confidence::Detected, None, 0)]);
    assert_eq!(detected.title().as_deref(), Some("Build from December 28, 2026"));
}

#[test]
fn titles_prefer_names_then_numbers() {
    let mut claims = vec![claim(number("1.4.2"), Confidence::Detected, None, 0)];
    assert_eq!(describe(build(1), &claims).title().as_deref(), Some("V1.4.2"));
    claims.push(claim(VersionFact::Name("December Update".into()), Confidence::UserConfirmed, None, 0));
    assert_eq!(describe(build(1), &claims).title().as_deref(), Some("December Update"));
    assert_eq!(describe(build(2), &claims).title(), None, "claims belong to one build only");
}

#[test]
fn weak_claims_do_not_replace_strong_ones_and_conflicts_are_reported() {
    let mut claims = Vec::new();
    record_claim(&mut claims, claim(number("1.4.2"), Confidence::Official, None, 0));
    record_claim(&mut claims, claim(number("9.9"), Confidence::UserConfirmed, Some(2), 99));
    let description = describe(build(1), &claims);
    assert_eq!(description.number.unwrap().value, "1.4.2");
    assert_eq!(description.conflicts.len(), 1);
    assert_eq!(description.conflicts[0].claims.len(), 2);
}

#[test]
fn a_peer_cannot_declare_itself_official() {
    let mine = claim(number("1.4.2"), Confidence::UserConfirmed, None, 0);
    let theirs = claim(number("6.6.6"), Confidence::Official, None, 50).received_from(DeviceId([9; 32]));
    assert_eq!(theirs.confidence, Confidence::UserConfirmed);
    assert_eq!(theirs.contributor, Some(DeviceId([9; 32])));
    assert_eq!(describe(build(1), &[theirs, mine]).number.unwrap().value, "1.4.2");
}

#[test]
fn a_user_can_correct_a_release_of_their_own_but_not_that_of_somebody_else() {
    let released = |text: &str, contributor, at| {
        let claim = claim(number(text), Confidence::Official, contributor, at);
        VersionClaim { source: MetadataSource::Release, ..claim }
    };
    let said = |at| claim(number("1.4.2"), Confidence::UserConfirmed, None, at);
    let shown = |claims: &[VersionClaim]| {
        let description = describe(build(1), claims);
        (description.number.unwrap().value, description.conflicts.len())
    };
    assert_eq!(shown(&[released("1.4", None, 5), said(5)]), ("1.4.2".into(), 0));
    assert_eq!(shown(&[released("1.4.3", None, 6), said(5)]).0, "1.4.3", "it was signed after that");
    let same = describe(build(1), &[released("1.4.2", None, 5), said(5)]).number.unwrap();
    assert_eq!(same.confidence, Confidence::Official, "the user agrees with what was signed");
    assert_eq!(shown(&[released("1.4", Some(9), 5), said(6)]).0, "1.4");
}

#[test]
fn corrections_replace_only_the_same_contributors_claim() {
    let mut claims = Vec::new();
    assert!(record_claim(&mut claims, claim(number("1.0"), Confidence::UserConfirmed, None, 1)));
    assert!(record_claim(&mut claims, claim(number("1.0"), Confidence::UserConfirmed, Some(2), 1)));
    assert!(record_claim(&mut claims, claim(number("1.1"), Confidence::UserConfirmed, None, 2)));
    assert!(!record_claim(&mut claims, claim(number("1.0"), Confidence::UserConfirmed, None, 1)), "stale replay");
    assert_eq!(claims.len(), 2);
    assert_eq!(describe(build(1), &claims).number.unwrap().value, "1.1");
}

#[test]
fn text_from_outside_is_bounded() {
    assert!(number("1.4").validate().is_ok());
    assert!(number("  ").validate().is_err());
    assert!(number("1\n2").validate().is_err());
    assert!(VersionFact::Name("x".repeat(121)).validate().is_err());
    assert!(VersionFact::Notes("line one\nline two".into()).validate().is_ok());
}

#[test]
fn order_is_transitive_and_unknown_when_unproven() {
    let mut graph = VersionGraph::new();
    graph.add(relation(2, NewerThan, 1, ReleaseHistory)).unwrap();
    graph.add(relation(3, NewerThan, 2, ReleaseHistory)).unwrap();
    assert_eq!(graph.relationship(build(3), build(1)), Relationship::Newer(ReleaseHistory));
    assert_eq!(graph.relationship(build(1), build(3)), Relationship::Older(ReleaseHistory));
    assert_eq!(graph.relationship(build(1), build(1)), Relationship::Same);
    assert_eq!(graph.relationship(build(1), build(7)), Relationship::Unknown);
    graph.add(relation(4, NewerThan, 3, Person)).unwrap();
    assert_eq!(
        graph.relationship(build(4), build(1)),
        Relationship::Newer(Person),
        "only as strong as the weakest step"
    );
}

#[test]
fn cycles_and_contradictions_are_refused_with_a_reason() {
    let mut graph = VersionGraph::new();
    graph.add(relation(2, NewerThan, 1, Person)).unwrap();
    graph.add(relation(3, NewerThan, 2, Person)).unwrap();
    assert_eq!(graph.add(relation(1, NewerThan, 3, Person)).unwrap_err().existing.len(), 2);
    assert!(graph.add(relation(1, NewerThan, 1, Person)).is_err());
    assert!(graph.add(relation(3, Alternative, 1, Person)).is_err());
    graph.add(relation(5, Divergent, 1, Person)).unwrap();
    assert!(graph.add(relation(5, NewerThan, 1, Person)).is_err());
    assert!(graph.add(relation(1, Alternative, 5, Person)).is_err());
    assert_eq!(graph.relations().len(), 3);
}

#[test]
fn signed_history_beats_opinion_when_rebuilding() {
    let (graph, rejected) = VersionGraph::from_relations(vec![
        relation(1, NewerThan, 2, Person),
        relation(2, NewerThan, 1, ReleaseHistory),
    ]);
    assert_eq!(graph.relationship(build(2), build(1)), Relationship::Newer(ReleaseHistory));
    assert_eq!(rejected, [relation(1, NewerThan, 2, Person)]);
}

#[test]
fn branches_from_one_release_are_divergent() {
    let mut graph = VersionGraph::new();
    graph.add(relation(2, NewerThan, 1, ReleaseHistory)).unwrap();
    graph.add(relation(3, NewerThan, 1, ReleaseHistory)).unwrap();
    assert_eq!(graph.relationship(build(2), build(3)), Relationship::Divergent);
}

proptest! {
    #[test]
    fn unix_days_round_trip(day in 0i64..2_900_000) {
        let date = CalendarDate::from_unix(day * 86_400).unwrap();
        prop_assert_eq!(date.to_unix(), day * 86_400);
    }

    #[test]
    fn descriptions_do_not_depend_on_claim_order(
        raw in prop::collection::vec((0u8..4, 0u8..4, 0u8..3, 0i64..4), 0..8),
        seed in any::<prop::sample::Index>(),
    ) {
        let confidence = [Confidence::Estimate, Confidence::Detected, Confidence::UserConfirmed, Confidence::Official];
        let claims: Vec<_> = raw.iter().map(|&(value, level, who, at)| {
            claim(number(&format!("1.{value}")), confidence[usize::from(level)], (who > 0).then_some(who), at)
        }).collect();
        let mut rotated = claims.clone();
        if !rotated.is_empty() {
            let by = seed.index(rotated.len());
            rotated.rotate_left(by);
        }
        prop_assert_eq!(describe(build(1), &claims).number.map(|n| n.value), describe(build(1), &rotated).number.map(|n| n.value));
    }

    #[test]
    fn no_sequence_of_additions_creates_a_cycle(edges in prop::collection::vec((0u8..6, 0u8..6), 0..40)) {
        let mut graph = VersionGraph::new();
        for (a, b) in edges {
            let _ = graph.add(relation(a, NewerThan, b, Person));
        }
        for a in 0..6 {
            for b in 0..6 {
                let forward = matches!(graph.relationship(build(a), build(b)), Relationship::Newer(_));
                let backward = matches!(graph.relationship(build(b), build(a)), Relationship::Newer(_));
                prop_assert!(!(forward && backward));
            }
        }
    }
}
