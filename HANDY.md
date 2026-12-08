# Starling Handy (inoffiziell)

Ein privater, **inoffizieller** Build von [Starling](https://github.com/starling-client/starling), das auf
[Sunrise](https://github.com/sunrise-org/sunrise) basiert. Er ist weder mit Starling noch mit Sunrise oder
Mojang verbunden. Kostenlos, ohne Werbung, ohne Anmeldung. Es gilt dieselbe Lizenz wie upstream
(PolyForm Shield mit den Starling/Sunrise Additional Terms, siehe `LICENSE` und `LICENSING.md`).

## Aufbau
- Die Commits `Upstream-Snapshot: …` enthalten den unveränderten Quellcode einer Starling-Preview, ohne den
  Ordner `.github`.
- Darauf liegen nur die eigenen Änderungen dieses Forks.

## Eigene Änderungen
- `.github/workflows/handy-android.yml`: baut die arm64-APK als „Starling Dev“, nur per Hand gestartet.
- „Vorrendern“ in der Weltauswahl: generiert eine Welt vom Menü aus vor (Sunrises `/pregen`), oder mit
  „Nur Fernsicht“ nur die Details der Fernsicht, ohne Chunks zu speichern.
- Fernsicht aus gespeicherten Chunks bis zum Horizont (wie Voxy), Zoom, End-Weitsicht.
- Seite „Handy“ in den Sunrise-Einstellungen (Extras): End-Reichweite und -Qualität (mit Auto), Details aus
  dem Seed, Schärfe in Blickrichtung, Aussichts-Modus, Zoom-Schärfe, Dunst, Akku-Modus und mehr.
  Gespeichert in `sunrise-handy.txt`.
- `tools/handy/measure.ps1` (Messung am Handy über die Steuerung) und `tools/handy/update.ps1`
  (Umzug auf eine neue Preview).

Eigener Code steckt in eigenen Dateien (`handy.rs`, `handy_*.rs`, `game/handy/`), in fremden Dateien nur
kurze, mit „Handy fork“ markierte Einhänge-Zeilen.
