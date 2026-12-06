//! Every feature's default timezone is the deployment's (09-29 R66): night,
//! points and lottery were Asia/Taipei, statistics Asia/Shanghai. A program
//! of its own, so GOUER_DEFAULT_TIMEZONE is set before anything reads it and
//! no other test sees it.
use gouer::{
    content::schedule::Night,
    engagement::{lottery::Lottery, points, stats},
};
use serde_json::json;

#[test]
fn every_feature_defaults_to_the_deployments_timezone() {
    // Neither of the zones written in before, so a hard-coded one fails.
    // SAFETY: the only test here; nothing else reads the environment.
    unsafe { std::env::set_var("GOUER_DEFAULT_TIMEZONE", "Asia/Kolkata") };
    assert_eq!(gouer::bot::lang::default_timezone(), "Asia/Kolkata");
    assert_eq!(Night::default().timezone, "Asia/Kolkata");
    assert_eq!(points::Settings::default().timezone, "Asia/Kolkata");
    assert_eq!(Lottery::default().timezone, "Asia/Kolkata");
    assert_eq!(stats::Settings::default().timezone, "Asia/Kolkata");
    // A group's saved zone stays.
    let saved = json!({"timezone":"Asia/Taipei"});
    let night: Night = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(night.timezone, "Asia/Taipei");
    let settings: points::Settings = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(settings.timezone, "Asia/Taipei");
    let lottery: Lottery = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(lottery.timezone, "Asia/Taipei");
    let settings: stats::Settings = serde_json::from_value(saved).unwrap();
    assert_eq!(settings.timezone, "Asia/Taipei");
}
