use std::fs;
use std::io::Cursor;

use super::*;

#[test]
fn binary_worker_round_trip_matches_json_worker() {
    let dir = std::env::temp_dir().join(format!("pristine-ipc-rt-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (file_a, file_b) = (dir.join("a.py"), dir.join("b.py"));
    fs::write(&file_a, "def f():\n    ...\n").unwrap();
    fs::write(&file_b, "x = 1; y = 2\n").unwrap();
    let (path_a, path_b) = (
        file_a.to_string_lossy().into_owned(),
        file_b.to_string_lossy().into_owned(),
    );
    let only = vec!["STR-25".to_string()];
    let mut json_in = encode_json_request(&path_a, &only, false).unwrap();
    json_in.extend(encode_json_request(&path_b, &only, false).unwrap());
    let mut json_out = Vec::new();
    run_json_loop(&mut Cursor::new(json_in), &mut json_out).unwrap();
    let mut bin_in = encode_binary_request(&path_a, Some((&only, false))).unwrap();
    bin_in.extend(encode_binary_request(&path_b, None).unwrap());
    let mut bin_out = Vec::new();
    run_binary_loop(&mut Cursor::new(bin_in), &mut bin_out).unwrap();
    let (mut jr, mut br) = (Cursor::new(json_out), Cursor::new(bin_out));
    let (mut jb, mut bb) = (Vec::new(), Vec::new());
    for _ in 0..2 {
        assert_eq!(
            read_reply(Protocol::Binary, &mut br, &mut bb).unwrap(),
            read_reply(Protocol::JsonLines, &mut jr, &mut jb).unwrap()
        );
    }
    assert!(read_reply(Protocol::Binary, &mut br, &mut bb).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn binary_frame_rejects_oversized_and_truncated_headers() {
    let mut buf = Vec::new();
    let empty = read_binary_frame::<Reply>(&mut Cursor::new(Vec::<u8>::new()), &mut buf).unwrap();
    assert!(empty.is_none());
    assert!(read_binary_frame::<Reply>(&mut Cursor::new(vec![1u8, 2]), &mut buf).is_err());
    let oversized = ((MAX_REPLY as u32) + 1).to_le_bytes();
    assert!(read_binary_frame::<Reply>(&mut Cursor::new(oversized), &mut buf).is_err());
}
