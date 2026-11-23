# EliteMic

Шумоподавление микрофона для речевого тренажёра: в записи остаётся голос человека
в гарнитуре, шум и голоса соседей по классу убираются. Linux (Mint 20+, Debian 11+)
и Windows 10/11 x64. Тренажёр пишет микрофон по умолчанию — менять его не нужно.

- **Linux:** виртуальный микрофон «EliteMic» в PulseAudio или PipeWire (как NoiseTorch):
  плагин LADSPA с RNNoise и гейтом, который запоминает уровень голоса в гарнитуре.
- **Windows:** фильтр APO на самой гарнитуре (как Equalizer APO). Пока только собран,
  на настоящей Windows не проверен.

Окно, трей с меню, автозапуск при входе, светлая и тёмная темы. Обновления приходят
с того же канала, что у EliteSIP и EliteRec (`releases/elitemic/linux/`).

Устройство и решения — [PRODUCT.md](PRODUCT.md), всё для разработки (сборка, проверки,
соглашения, результаты замеров) — [AGENTS.md](AGENTS.md).

## Сборка и проверки

```bash
cargo test
scripts/build-linux.sh                       # под glibc 2.31 (Mint 20); настройка — в шапке скрипта
python3 scripts/package-deb.py               # dist/elitemic_<версия>_amd64.deb
scripts/container-test.sh ubuntu:20.04 pulseaudio   # фильтр в настоящем звуковом сервере
scripts/update-e2e.sh ubuntu:20.04           # обновление с тестового канала
```

## Установка

```bash
sudo apt install ./elitemic_<версия>_amd64.deb
```

Пакет ставит плагин в `/usr/lib/ladspa`, окно в меню («EliteMic»), автозапуск трея при
входе и службу обновлений `elitemic-updater` (только в пакете, собранном с настройкой канала).
При входе трей сам создаёт микрофон EliteMic и делает его микрофоном по умолчанию.

## Выпуск

```bash
scripts/release.sh --version X.Y.Z --notes "что нового"   # тесты, сборка, пакет, подпись, метка
scripts/publish.sh --version X.Y.Z                        # выкладка на канал и сверка
```

Ключ подписи и настройка канала — в `~/.config/EliteMic-release` (вне Git).

## Лицензия

Программа не свободная, как EliteSIP: распространяется только среди рабочих мест
заказчика. Все права защищены. Сторонние компоненты — под своими лицензиями
(`packaging/debian/copyright`).
