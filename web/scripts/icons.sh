#!/bin/sh
# Regenerates the PNG app icons from static/icon.svg (needs Inkscape or ImageMagick).
set -eu
cd "$(dirname "$0")/../static"
for size in 192 512; do
	if command -v inkscape >/dev/null 2>&1; then
		inkscape icon.svg --export-type=png --export-filename="icons/icon-$size.png" -w "$size" -h "$size" >/dev/null 2>&1
	else
		convert -background none -density 384 icon.svg -resize "${size}x${size}" "icons/icon-$size.png"
	fi
done
if command -v inkscape >/dev/null 2>&1; then
	inkscape icon-maskable.svg --export-type=png --export-filename=icons/maskable-512.png -w 512 -h 512 >/dev/null 2>&1
else
	convert -background none -density 384 icon-maskable.svg -resize 512x512 icons/maskable-512.png
fi
echo "icons written to static/icons/"
