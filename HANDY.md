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
- Geplant: „Vorrendern“, um eine Welt vom Menü aus vorzugenerieren (nutzt Sunrises `/pregen`).
