# Settings shared by every demo tape, with the look of byteseek's. Each tape records taller
# than it needs, and demo/render.py crops the screenshot to the text.
Set Theme "Tomorrow Night Bright"
Set FontFamily "JetBrains Mono, JetBrainsMono NF"
Set FontSize 16
Set Width 1200
Set Height 900
Set Padding 32
Set LineHeight 1.0
Set LetterSpacing 0
Set TypingSpeed 0
Set CursorBlink false

Env COLORTERM "truecolor"

Hide
# Recordings are for people, so they have color wherever they are made.
Type "unset NO_COLOR && export PATH=$PWD/target/release:$PATH PS1='$ ' && cd $(mktemp -d) && clear"
Enter
Sleep 500ms
Show
