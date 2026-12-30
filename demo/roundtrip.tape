# Render from the repository root with: python demo/render.py demo/roundtrip.tape
Output demo/roundtrip.gif
Source demo/setup.tape

Type "printf 'Dinner at 7, bring the good cheese' > note.txt"
Enter
Sleep 500ms
Type "qoolr encode note.txt -o note.png --palette viridis8"
Enter
Sleep 1500ms
Type "qoolr decode note.png"
Enter
Sleep 1500ms
Screenshot docs/roundtrip.png
Sleep 500ms
