# Render from the repository root with: python demo/render.py demo/decode.tape
Output demo/decode.gif
Source demo/setup.tape

Hide
# The photo with the scribbles in docs/photos.webp.
Type "ffmpeg -v error -i $OLDPWD/docs/photos.webp -vf crop=560:560:0:572 -q:v 2 photo.jpg && clear"
Enter
Sleep 1s
Show

Type "qoolr decode photo.jpg -o notes.txt"
Enter
Sleep 1500ms
Type "head -n 5 notes.txt"
Enter
Sleep 500ms
Screenshot docs/decode.png
Sleep 500ms
