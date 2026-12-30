# Moods & Contextual Taste Profiles

Contextual mood, energy/vibe (`Upbeat`, `Balanced`, `Lowkey`, `Focus`), time-of-day, day-of-week, and language / language-mix clustering are implemented as an extension in [extensions/taste_explorer/README.md](../extensions/taste_explorer/README.md).

It runs on the fly inside Moosync's WASM extension runtime with two toggleable ML modes:

- **Option 1 (`AudioMl`)** — acoustic descriptors from AcousticBrainz (with metadata estimation fallback) + compact 2-layer residual neural encoder.
- **Option 3 (`MetadataLite`)** — lightweight metadata feature hashing for slower devices.
