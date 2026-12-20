use super::*;
use crate::services::osv_scanner::scan_evidence;

#[test]
fn diagnostic_gaps_retain_findings_but_fail_verification() {
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let lockfile = lockfile(&directory).canonicalize().unwrap();
    let valid = diagnostics(&lockfile, 2);
    let cases = vec![
        valid.replacen("Scanned", "Extraction ledger unavailable\nScanned", 1),
        valid.replace(&lockfile.to_string_lossy().into_owned(), "/other/uv.lock"),
        valid.replace("0 dirs visited, 1 inodes visited", "1 dirs visited, 2 inodes visited"),
        valid.replacen("End status:", "Warning: database is unavailable\nEnd status:", 1),
        diagnostics(&lockfile, 0),
    ];
    for stderr in cases {
        let (problem, packages) = scan_evidence(Some(1), &stderr, &lockfile);
        assert_eq!(
            problem.as_deref(),
            Some("osv-scanner reported an incomplete or unrecognized scan diagnostic")
        );
        assert_eq!(packages, None);
    }
    let stderr = valid.replacen("End status:", "Filtered 1 package\nEnd status:", 1);
    let result = scan_output(&lockfile, VULNERABLE.as_bytes(), stderr, 1);
    assert_eq!(result.stdout, VULNERABLE);
    assert_eq!(result.returncode, Some(1));
    assert_eq!(result.extracted_packages, None);
    assert!(result.problem.unwrap().contains("unrecognized scan diagnostic"));
}

#[test]
fn diagnostic_duration_forms_match_the_native_contract() {
    let lockfile = Path::new("/fixtures/uv.lock");
    let stderr = "Starting filesystem walk for root: /\nScanned /fixtures/uv.lock file and found 1 package\nEnd status: 0 dirs visited, 1 inodes visited, 1 Extract calls, 1h2m3.5s4ms5µs6ns elapsed, 7s wall time\n";
    assert_eq!(scan_evidence(Some(0), stderr, lockfile), (None, Some(1)));
    assert_eq!(
        scan_evidence(Some(0), "", lockfile).0.as_deref(),
        Some("osv-scanner reported an incomplete or unrecognized scan diagnostic")
    );
}
