//! Best-effort system cue. A missing sound service never blocks play.
use std::process::{Child, Command, Stdio};

#[derive(Default)]
pub struct Cue(Option<Child>);

impl Cue {
    pub fn poll(&mut self) {
        if self
            .0
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
        {
            self.0 = None;
        }
    }

    pub fn play(&mut self) {
        self.poll();
        if self.0.is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        let (player, args) = ("/usr/bin/afplay", &["/System/Library/Sounds/Pop.aiff"][..]);
        #[cfg(target_os = "linux")]
        let (player, args) = ("/usr/bin/canberra-gtk-play", &["--id=complete"][..]);
        self.0 = Command::new(player)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
    }
}

impl Drop for Cue {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
