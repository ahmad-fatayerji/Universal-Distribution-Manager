//! Looks at the Steam installation of this computer, if there is one. Reads
//! only, and prints no names.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{BuildId, Confidence, OpContext};
use udm_integrations::{DetectRequest, InstallState, detect, steam};

#[test]
#[ignore = "depends on the programs installed on this computer"]
fn installed_applications_are_described_consistently() {
    let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let started = Instant::now();
    let apps = steam::discover();
    println!("{} applications in {:?}", apps.len(), started.elapsed());
    for (index, app) in apps.iter().enumerate() {
        assert!(app.folder.is_dir() && !app.name.trim().is_empty());
        assert_eq!(steam::app_for_folder(&app.folder).as_ref(), Some(app));
        let request =
            DetectRequest { path: &app.folder, build: BuildId([1; 32]), scope: None, steam: Some(app), now_unix };
        let started = Instant::now();
        let found = detect(&request, &OpContext::detached()).unwrap();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(60));
        assert_eq!(found.suggested_name, app.name);
        let name = found.claims.iter().any(|c| matches!(c.fact, VersionFact::Name(_)));
        assert_eq!(name, app.state() == InstallState::Installed && app.build_id.is_some());
        let dates = found.claims.iter().filter(|c| matches!(c.fact, VersionFact::ReleaseDate(_)));
        assert!(dates.clone().filter(|c| c.confidence == Confidence::Estimate).count() <= 1);
        let numbers: Vec<_> = found
            .claims
            .iter()
            .filter_map(|c| match (&c.fact, &c.source) {
                (VersionFact::Number(number), MetadataSource::Executable(_)) => Some(format!("{number} (program)")),
                (VersionFact::Number(number), _) => Some(format!("{number} (file)")),
                _ => None,
            })
            .collect();
        println!("{index}: {:?}, {numbers:?}, {} dates, {took:?}", app.state(), dates.count());
    }
}
