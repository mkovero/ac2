//! Buckets follow the wall clock; a stepped wall clock closes them and says so.

use super::*;

#[test]
fn wake_shadow_wall_time_stepping_back_closes_the_minute() {
    let mut s = Sim::new(1024);
    s.run(150.0, steady);
    s.wall_shift = -30_000_000_000;
    s.run(330.0, steady);
    let minutes = s.rows(Row::Minute);
    let stepped: Vec<&String> = minutes
        .iter()
        .filter(|r| r.contains("; wall time and frame count disagree by "))
        .collect();
    assert_eq!(stepped.len(), 1, "{minutes:#?}");
    assert!(stepped[0].starts_with("wake shadow, minute: at 1764892920."));
    assert_eq!(after(stepped[0], " ("), "31", "{}", stepped[0]);
    // The minute after the step starts where the wall clock now reads, and the line goes
    // on: the stamp clock did not step.
    let next = minutes
        .iter()
        .position(|r| r.contains("; wall time and frame count disagree by "))
        .map(|k| &minutes[k + 1])
        .expect("a row after");
    assert!(
        next.starts_with("wake shadow, minute: at 1764892920."),
        "{next}"
    );
    assert_eq!(after(next, " ("), "60", "{next}");
    assert!(minutes.iter().all(|r| after(r, " line ") == "1"));
    assert!(s.rows(Row::Break).is_empty());
    assert_eq!(ends_carried(&s), 1);
    // After the step back the next minute row covers the same wall seconds again.
    let seconds = s.rows(Row::Seconds);
    let again: Vec<&String> = seconds
        .iter()
        .filter(|r| r.starts_with("wake shadow, seconds: 1764892920 "))
        .collect();
    assert_eq!(again.len(), 2, "{seconds:#?}");
    assert!(again[0].ends_with(" s"), "{}", again[0]);
    // The second the step fell in is cut short and may miss its least-late wake.
    for r in &minutes {
        assert!(tri(r, "floor")[1].abs() <= 0.1, "{r}");
    }
}

#[test]
fn wake_shadow_wall_time_jumping_forward_closes_minute_and_hour() {
    let mut s = Sim::new(1024);
    s.run(150.0, steady);
    s.wall_shift = 7_200_000_000_000;
    s.run(300.0, steady);
    let minutes = s.rows(Row::Minute);
    assert_eq!(
        minutes
            .iter()
            .filter(|r| r.contains("; wall time and frame count disagree by "))
            .count(),
        1,
        "{minutes:#?}"
    );
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    assert!(
        hours[0].contains("; wall time and frame count disagree by +7200 s"),
        "{}",
        hours[0]
    );
    assert!(
        minutes
            .last()
            .expect("rows")
            .starts_with("wake shadow, minute: at 176490")
    );
}

#[test]
fn wake_shadow_wall_reading_a_little_back_stays_in_its_bucket() {
    let mut s = Sim::new(1024);
    s.run(150.0, steady);
    // A late hand-off: one block reads 0.8 s late, the next ones on time again.
    s.wall_shift = 800_000_000;
    s.step(BlockFlags::NONE, steady);
    s.wall_shift = 0;
    s.run(250.0, steady);
    let minutes = s.rows(Row::Minute);
    assert_eq!(minutes.len(), 3, "{minutes:#?}");
    assert!(minutes.iter().all(|r| !r.contains("disagree")));
}
