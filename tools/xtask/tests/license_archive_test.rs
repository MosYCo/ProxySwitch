use backswitch_tools::license_archive::write_license_archive;
use backswitch_tools::ziputil::zip_entries;
use std::fs;

#[test]
fn license_archive_contains_root_notices_and_sorted_license_files() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("LICENSE"), b"root license").unwrap();
    fs::write(root.path().join("THIRD_PARTY_NOTICES.md"), b"notices").unwrap();
    fs::create_dir_all(root.path().join("licenses/sub")).unwrap();
    fs::write(root.path().join("licenses/a.txt"), b"license a").unwrap();
    fs::write(root.path().join("licenses/sub/b.txt"), b"license b").unwrap();
    let output = root.path().join("THIRD_PARTY_LICENSES.zip");
    write_license_archive(root.path(), &output).unwrap();
    let entries = zip_entries(&fs::read(&output).unwrap()).unwrap();
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "LICENSE",
            "THIRD_PARTY_NOTICES.md",
            "licenses/a.txt",
            "licenses/sub/b.txt"
        ]
    );
    assert_eq!(entries[0].1, b"root license");
    assert_eq!(entries[3].1, b"license b");
}
