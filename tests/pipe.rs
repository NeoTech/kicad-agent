use std::process::Command;

#[test]
fn a_closed_pipe_ends_quietly() {
    for call in ["tools", "help"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_kicad-agent")).arg(call).stdout(writer).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{call}: {}", String::from_utf8_lossy(&out.stderr));
    }
}
