# Recorded by .github/workflows/demo.yml with charmbracelet/vhs
Output docs/demo.gif

Set Shell "bash"
Set FontSize 20
Set Width 1200
Set Height 560
Set Padding 28
Set Theme "Catppuccin Mocha"
Set TypingSpeed 45ms
Set WindowBar Colorful
Set BorderRadius 12
Set Margin 18
Set MarginFill "#1e1e2e"

Hide
Type "export PATH=$PWD/dl/target/release:$PATH; export PS1='\[\e[38;5;117m\]❯\[\e[0m\] '; cd /tmp; clear"
Enter
Sleep 500ms
Show

Type "# an exact download: percent, size, speed, ETA"
Sleep 600ms
Enter
Type "dl --limit 14MB https://ash-speed.hetzner.com/100MB.bin"
Sleep 500ms
Enter
Wait+Screen@40s /saved/
Sleep 1.5s

Type "# any command, its own progress bar is read too"
Sleep 600ms
Enter
Type "dl run -- curl -L --limit-rate 12M -o big.iso https://ash-speed.hetzner.com/100MB.bin"
Sleep 500ms
Enter
Wait+Screen@40s /100 +100(\.0)?M +100 +100(\.0)?M/
Sleep 1.5s

Type "dl run --label 'flaky install' -- false"
Sleep 400ms
Enter
Sleep 1.2s

Type "dl list"
Sleep 400ms
Enter
Sleep 4s
