# Translations

These files hold the words shown in the app. You do not need to edit them to pick a language. Open **Settings** in Manager and choose the language there.

These files are trimmed copies of the translations in the original F76Manager by ModdedWolf
(<https://github.com/ModdedWolf/F76Manager>, MIT licensed; see `LICENSE.upstream`). Each one holds only the keys
`src/i18n.rs` looks up. Regenerate them from a checkout of the original with:

    tools/import-locales.py <path to the F76Manager checkout>

The script leaves out the original texts whose English means something different here (Windows-only advice), so the port's
English is shown for those instead.
