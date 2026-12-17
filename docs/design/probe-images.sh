#!/usr/bin/env bash
# Probe which inline-image protocols the current terminal supports (dev aid for M0).
# Run it directly in any terminal (not via a pipe):  bash probe-images.sh
# Look at the screen: each section either shows the picture or prints garbage/nothing.
set -u
DIR="$(cd "$(dirname "$0")" && pwd)"
IMG="$DIR/probe.png"
B64="$(base64 < "$IMG" | tr -d '\n')"

echo "TERM=$TERM  TERM_PROGRAM=${TERM_PROGRAM:-}  size=$(tput cols)x$(tput lines)"

# --- 1. Device Attributes: '4' in the reply means sixel support ---
if [ -t 0 ]; then
  old=$(stty -g); stty raw -echo min 0 time 10
  printf '\e[c' > /dev/tty
  reply=$(dd bs=1 count=64 2>/dev/null < /dev/tty | tr -d '\e')
  stty "$old"
  echo "DA1 reply: ${reply:-<none>}   (contains ';4;' or ';4c' => sixel)"
fi

# --- 2. Cell pixel size (needed to size images): CSI 16 t ---
if [ -t 0 ]; then
  old=$(stty -g); stty raw -echo min 0 time 10
  printf '\e[16t' > /dev/tty
  reply=$(dd bs=1 count=32 2>/dev/null < /dev/tty | tr -d '\e')
  stty "$old"
  echo "Cell size reply: ${reply:-<none>}   (format [6;H;Wt)"
fi

echo
echo "=== iTerm2 inline image protocol (OSC 1337) ==="
printf '\e]1337;File=inline=1;width=20;preserveAspectRatio=1:%s\a\n' "$B64"
echo "^ picture above? => iTerm2 protocol OK"

echo
echo "=== Kitty graphics protocol ==="
# chunked transmission, 4096 bytes per chunk
rest="$B64"; first=1
while [ -n "$rest" ]; do
  chunk="${rest:0:4096}"; rest="${rest:4096}"
  more=0; [ -n "$rest" ] && more=1
  if [ $first -eq 1 ]; then
    printf '\e_Gf=100,a=T,c=20,m=%d;%s\e\\' "$more" "$chunk"; first=0
  else
    printf '\e_Gm=%d;%s\e\\' "$more" "$chunk"
  fi
done
printf '\n'
echo "^ picture above? => Kitty protocol OK"

echo
echo "=== Unicode half-blocks (fallback, always works) ==="
for r in 0 1 2; do
  for c in $(seq 0 19); do printf '\e[38;5;%dm\e[48;5;%dm▀' $((196+c%6)) $((21+r*6+c%6)); done
  printf '\e[0m\n'
done
echo "^ coloured blocks => half-block fallback OK"
