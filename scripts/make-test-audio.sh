#!/bin/bash
# Synthetic classroom mix for smoke tests (macOS only: uses `say` and sox).
# Five 6-second segments: user | neighbour | both | neighbour | user.
set -euo pipefail
cd "$(dirname "$0")/.."
out=testdata
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

speak() { say -v Milena -r 185 -o "$tmp/$1.aiff" "$2" && sox "$tmp/$1.aiff" -r 48000 -c 1 -b 16 "$tmp/$1.wav" pad 0 8 trim 0 6; }
speak u1 "Диспетчер, говорит борт двести сорок один, прошу разрешения на запуск двигателей."
speak u2 "Понял вас, занимаю эшелон сто двадцать, курс триста пятьдесят."
speak u3 "Выполняю четвёртый разворот, шасси выпущены, к посадке готов."
speak n1 "Слушай, а ты вчера видел, какая погода была на аэродроме? Сплошной туман."
speak n2 "Нет, я сначала проверяю топливо, потом давление, потом уже докладываю."
speak n3 "Подожди, у меня тут опять всё зависло, сейчас перезапущу и попробую снова."
sox -n -r 48000 -c 1 -b 16 "$tmp/sil.wav" trim 0 6

sox "$tmp/u1.wav" "$tmp/sil.wav" "$tmp/u2.wav" "$tmp/sil.wav" "$tmp/u3.wav" "$out/user.wav" gain -n -3
sox "$tmp/sil.wav" "$tmp/n1.wav" "$tmp/n2.wav" "$tmp/n3.wav" "$tmp/sil.wav" "$tmp/far.wav" pitch -300 reverb 60 lowpass 5000 trim 0 30 gain -n -3
sox -n -r 48000 -c 1 -b 16 "$out/noise.wav" synth 30 pinknoise vol 0.004

for db in 10 15 20 25; do
  sox "$tmp/far.wav" "$tmp/far_$db.wav" gain -$db
  sox -m -v 1 "$out/user.wav" -v 1 "$tmp/far_$db.wav" -v 1 "$out/noise.wav" "$out/classroom_n$db.wav"
done
cp "$tmp/far_20.wav" "$out/neighbour_n20.wav"
ls -la "$out"
