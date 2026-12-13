# The README's demo GIF. Re-render after UI changes, from the repo root:
#
#   cargo build --release && vhs assets/demo.tape
#
# Needs vhs, ttyd and ffmpeg. Saved positions and config go to a throwaway
# directory, so your own aren't read or touched.

Output assets/demo.gif

Set Shell bash
Set FontSize 16
Set Width 900
Set Height 440
Set Padding 12
Set Theme "Catppuccin Mocha"
Set TypingSpeed 60ms
Set Framerate 24

Env XDG_STATE_HOME "/tmp/rsvp-demo/state"
Env XDG_CONFIG_HOME "/tmp/rsvp-demo/config"

Hide
Type "rm -rf /tmp/rsvp-demo && export PATH=$PWD/target/release:$PATH && cd tests/fixtures && clear"
Enter
Show

Type "rsvp sample.pdf --wpm 400"
Sleep 300ms
Enter

# Play up to the code block, which pauses in its own panel.
Sleep 10500ms

# Leave the block and read on.
Space
Sleep 1500ms

# Table of contents, then close it.
Type "t"
Sleep 1500ms
Escape
Sleep 500ms

Type "q"
Sleep 500ms
