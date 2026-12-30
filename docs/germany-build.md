# Germany Localized Build (Wireless CarPlay + Wireless/Wired Android Auto + German UI)

Branch `de-localization` on `eytschjey/vw-rcd330-desay-b-version-air`.

## Target Hardware
- **Unit:** VW RCD 330 Desay `6RD 035 187B` (PQ, `HW 036`)
- **Base firmware:** Stock `SW0317` (`6RD_035_187B_TR7247_SW0317_20200303.bin`, SHA-256 `8460c094cb00624d1484481fe4b9a7f2582bb283fab08f95955ff0905fdcaf8d`, MD5 `c7d9bd20d4eaa929d91e4dcbe75bfba3`)
- **Upgrade note:** Coming from `0357`, flash untouched stock `SW0317` first, verify `036/0317`, then flash the combined build.

## What Is Included
1. **Germany defaults (`src/boot/wcp.conf`, `src/boot/wcp-init`, `src/wcp/`):**
   - `WCP_COUNTRY=DE`, `WCP_LANG=de` (iAP2 `CurrentLanguage`/`SupportedLanguage`), `WCP_VIDEO_PROBE=""` (off by default, speed lock enabled).
   - German App-Connect labels (`Telefone`, `+ Telefon hinzufügen`, `Telefon entfernen?`).
   - `WCP_DISABLE_MIRRORLINK=1`, `WCP_DISABLE_CARLIFE=0` (Android Auto runs in the CarLife slot).
   - First-boot seeding of `/storage/data/data/aa/lang` (`de`) and `/storage/data/data/aa/appearance` (`T=red L=auto`) when combined with `desay-rcd330-android-auto`.
2. **German FM/AM radio lists & umlaut RDS support:**
   - `tools/radio-lists/de.txt` (61 FM stations across Baden-Württemberg, Hessen, Bayern + nationwide, `*` RDS-matched to avoid cross-state frequency collisions) and `de-am.txt`.
   - `src/libwcp-radio/stations.h` & `tools/radio_stations.py` hardened for 2-byte UTF-8 umlauts and case-insensitive umlaut RDS matching.
3. **Wireless Android Auto (Phase 2) + Full German UI (`desay-rcd330-android-auto`):**
   - `wcpd` advertises both iAPv2 (RFCOMM ch 1) and Android Auto (`4de17a00-52cb-11e6-bdf4-0800200c9a66`, RFCOMM ch 2) via `sdp_server.rs` & `ssp_agent.rs`, and runs `aa_wpp.rs` to hand out `wlan1` AP credentials + `192.168.43.1:5277`.
   - `patches/desay-aa-wireless.patch` applies to `dniHze/desay-rcd330-android-auto` to enable `livi_aa::server::run(5277)` (`AA_WIFI=1`) in `aa-headless` and write `/tmp/run/aa/active` for CarPlay/AA mutual exclusion.
   - `scripts/merge_aa.py` merges `desay-rcd330-android-auto`'s `svp.bin` with `330 Air`'s `out/payload/` into `out/combined/6RD_035_187B_TR7247_SW0317_20200303.bin`.

## Reproducing the Combined Build on Another Machine
1. Place stock `6RD_035_187B_TR7247_SW0317_20200303.bin` + `.bin.md5` into `firmware/` and run `./build.sh`.
2. Clone `https://github.com/dniHze/desay-rcd330-android-auto` beside this repo, apply `patches/desay-aa-wireless.patch`, populate `i18n/strings.csv` locally from stock `libUIPublic.so`, and build `aa-headless.armhf`, `aa-bridge.armhf`, and `sysupdate/build_update.py --base 0317 --build-id de-phase2 --accept-new`.
3. Merge both images:
   ```bash
   python3 -I scripts/merge_aa.py \
     firmware/6RD_035_187B_TR7247_SW0317_20200303.bin \
     ../desay-rcd330-android-auto/out/de-phase2/6RD_035_187B_TR7247_SW0317_20200303.bin \
     out/payload out/combined
   ```
4. Verified combined image MD5 (from this build): `c6812faaf1f84c76f1d9c9d021b0c4c0`.
