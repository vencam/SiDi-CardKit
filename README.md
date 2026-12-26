# SiDi CardKit

[English](#english) · [Česky](#česky)

## English

A Windows app that creates and updates SD cards for the [SiDi and SiDi128](https://github.com/ManuFerHi/SiDi-FPGA) FPGA boards.

**[⬇ Download SiDi-CardKit.exe](https://github.com/vencam/SiDi-CardKit/releases/latest)** · 64-bit Windows (tested on Windows 11), no installation

![Overview of a card](docs/overview-en.png)

- Reads a card and compares it with the latest cores, menu and firmware on GitHub. New releases are found automatically, the app does not need to be rebuilt.
- Fills an empty card, or updates only what is already on a used one. You choose what gets written.
- Builds arcade games (`.rom` + `.arc`) from MAME zips you already own, and rebuilds them when their core changes.
- Sorts your computer and console games into the folders where cores look for them. Zip, 7z and rar archives are read too. The system is recognised by the folder name or file type, otherwise you choose it, and you can untick any game.
- Marks cores that appeared in the repositories since you last read a card as **new**. The label stays until you close the app; nothing is selected for you.
- The **To do** page shows only what needs attention: what to update, what the app can add and what you have to get. **Save as TXT…** saves the list of files you have to get. **Choose a folder…** searches a folder such as Downloads, copies the missing system files to the card (also from zips) and prepares the games it finds. **Check** re-checks the card without a full reload. **Not wanted** hides an item for good; you can restore it from the same page.
- Lists everything that is missing: cores, BIOS and system files, and arcade zips with the MAME version, the files needed and where they go. It also explains step by step what to do next, and the list can be saved as text or CSV. Each item you have to get is marked **free** or **commercial**.
- Downloads the few arcade games whose owners released them for free, from the [MAME project site](https://www.mamedev.org/roms/). You confirm non-commercial use first.
- Deletes games, cores and broken zips from the card on the **Delete from card** page. It shows the exact list, asks for confirmation and copies every file to this computer before deleting it.

![What to update, add and get](docs/todo-en.png)

### Use

1. Insert an SD card formatted as exFAT or FAT32 and start `SiDi-CardKit.exe`.
2. Choose the card and the board (SiDi or SiDi128), then click **Read card**. Reading never writes to the card.
3. Check the selection and click **Write to card…**. The app shows the plan and asks for confirmation.
4. Eject the card with "Safely Remove Hardware".

For arcade games, add the folder with your zips on the **Arcade games** page. Subfolders, 7z and rar archives and zips packed inside a larger archive are read too. A zip with something extra at the end of its name, such as `game (1).zip`, is recognised by its contents. If a zip has a completely different name, click **Search by contents** on the **To do → Get** page: it compares the contents of all archives in your folders, including 7z and rar, whatever they are called.

**Firmware.** The app only stores `firmware.upg` on the card; you confirm the upgrade in the SiDi menu. On the classic SiDi, a board with firmware older than 14 December 2023 must be upgraded to the intermediate version first, otherwise it may be bricked. The app offers both.

### Good to know

- Windows may warn about an unknown publisher because the exe is not signed. Choose *More info → Run anyway* only if you trust where you got it.
- Replaced files are first copied to `%LOCALAPPDATA%\SiDi CardKit\backup`. To undo a change, copy them back.
- Deleted files go to the same folder. Saves, high scores, settings, BIOS files, the menu and firmware are not offered for deletion, and a ROM shared with another game stays until you delete that game too. Backups are never removed automatically, so clear the folder yourself when you need the space.
- Saves, disk images and your own versions of system files are never overwritten.
- Older SiDi arcade cores are published as RAR archives. Unpacking them needs a current Windows 11; without it those cores are skipped.
- No commercial games or copyrighted BIOS files are included or downloaded. You need your own.
- For a computer or console core the app does not know yet, it cannot tell which BIOS is needed. It links to the core's readme instead.
- The app connects only to GitHub, and to the MAME project site when you download a free game. It sends no personal data.

**Changing sources.** *Edit sources* creates `sources.json` with repository addresses and placement rules. Once the file exists, it is used instead of the built-in one; delete it to go back.

### Build

`powershell -ExecutionPolicy Bypass -File sestavit.ps1` builds `dist\SiDi-CardKit.exe`. The script expects a Rust `x86_64-pc-windows-gnu` toolchain with the `llvm-tools` component in `.toolchain` (`rustup` and `cargo` folders), and `llvm-ar.exe` copied to `.toolchain\bin\dlltool.exe`. With the MSVC toolchain, plain `cargo build --release` should do; this has not been tested.

## Česky

Aplikace pro Windows, která vytváří a aktualizuje SD karty pro FPGA desky [SiDi a SiDi128](https://github.com/ManuFerHi/SiDi-FPGA).

**[⬇ Stáhnout SiDi-CardKit.exe](https://github.com/vencam/SiDi-CardKit/releases/latest)** · 64bitové Windows (vyzkoušeno na Windows 11), bez instalace

![Přehled karty](docs/overview-cs.png)

- Přečte kartu a porovná ji s nejnovějšími jádry, menu a firmwarem na GitHubu. Nové verze pozná sama, aplikace se kvůli nim nemusí znovu sestavovat.
- Prázdnou kartu naplní, na používané aktualizuje jen to, co už na ní je. Co se zapíše, si vybereš.
- Ze zipů pro MAME, které už máš, složí arkádové hry (`.rom` + `.arc`). Když se změní jejich jádro, složí je znovu.
- Tvoje hry pro počítače a konzole rozdělí do složek, kde je jádra hledají. Čte i archivy zip, 7z a rar. Systém pozná podle názvu složky nebo přípony, jinak si ho vybereš, a každou hru můžeš odškrtnout.
- Jádra, která v repozitářích přibyla od posledního načtení karty, označí štítkem **nové**. Štítek vydrží do zavření aplikace a výběr k zápisu nemění.
- Stránka **Co řešit** ukáže jen to, co potřebuje pozornost: co aktualizovat, co aplikace doplní a co musíš sehnat. **Uložit do TXT…** uloží seznam souborů, které musíš sehnat. **Vybrat složku…** prohledá třeba Stažené, chybějící systémové soubory zkopíruje na kartu (i ze zipů) a nalezené hry připraví k zápisu. **Zkontrolovat** projde kartu znovu bez celého načítání. **Nechci** položku natrvalo schová, vrátit ji jde na stejné stránce.
- Sepíše všechno, co chybí: jádra, BIOSy a systémové soubory i zipy arkád s verzí MAME, potřebnými soubory a místem, kam patří. Krok za krokem popíše, jak pokračovat, a seznam jde uložit jako text nebo CSV. U všeho, co máš sehnat, je štítek **zdarma**, nebo **komerční**.
- Pár arkádových her, které jejich majitelé uvolnili zdarma, stáhne z [webu projektu MAME](https://www.mamedev.org/roms/). Nejdřív potvrdíš nekomerční použití.
- Na stránce **Smazat z karty** smaže hry, jádra a vadné zipy. Ukáže přesný seznam, počká na potvrzení a každý soubor před smazáním zkopíruje do počítače.

![Co aktualizovat, doplnit a sehnat](docs/todo-cs.png)

### Použití

1. Vlož SD kartu naformátovanou na exFAT nebo FAT32 a spusť `SiDi-CardKit.exe`.
2. Vyber kartu a desku (SiDi nebo SiDi128) a klikni na **Načíst kartu**. Při načítání se na kartu nic nezapisuje.
3. Zkontroluj výběr a klikni na **Zapsat na kartu…**. Aplikace ukáže plán a počká na potvrzení.
4. Kartu odeber přes „Bezpečně odebrat hardware“.

Složku se zipy pro arkády přidáš na stránce **Arkádové hry**. Prohledají se i podsložky, archivy 7z a rar a zipy zabalené ve větším archivu. Zip s něčím navíc na konci názvu, třeba `hra (1).zip`, aplikace pozná podle obsahu. Když se zip jmenuje úplně jinak, klikni na stránce **Co řešit → Sehnat** na **Hledat podle obsahu**: porovná obsah všech archivů ve složkách, i 7z a rar, bez ohledu na název.

**Firmware.** Aplikace jen uloží `firmware.upg` na kartu, nahrání do desky potvrdíš v menu SiDi. Klasické SiDi s firmwarem starším než 14. 12. 2023 potřebuje nejdřív mezikrok, jinak se deska může poškodit. Aplikace nabízí obojí.

### Dobré vědět

- Windows můžou varovat před neznámým vydavatelem, protože exe není podepsané. *Další informace → Přesto spustit* zvol, jen když důvěřuješ zdroji, odkud ho máš.
- Nahrazované soubory se nejdřív zkopírují do `%LOCALAPPDATA%\SiDi CardKit\backup`. Změnu vrátíš tím, že je zkopíruješ zpátky.
- Do stejné složky se ukládají i smazané soubory. Uložené pozice, rekordy, nastavení, BIOSy, menu a firmware se ke smazání nenabízejí a společná ROM zůstane, dokud nesmažeš i druhou hru, která ji používá. Zálohy se samy nemažou, takže když budeš potřebovat místo, složku promaž.
- Uložené pozice, obrazy disků a tvoje vlastní verze systémových souborů se nikdy nepřepisují.
- Starší arkádová jádra pro SiDi vycházejí v archivech RAR. K rozbalení je potřeba aktuální Windows 11, jinak se přeskočí.
- Aplikace neobsahuje ani nestahuje komerční hry a chráněné BIOSy. Potřebuješ vlastní.
- U počítače nebo konzole, kterou aplikace ještě nezná, nepozná potřebný BIOS. Místo toho odkáže na návod jádra.
- Připojuje se jen ke GitHubu a při stažení volné hry k webu projektu MAME. Neposílá žádné osobní údaje.

**Změna zdrojů.** *Upravit zdroje* založí `sources.json` s adresami repozitářů a pravidly umístění. Jakmile soubor existuje, používá se místo vestavěného. Když ho smažeš, platí zase vestavěný.

### Sestavení

`powershell -ExecutionPolicy Bypass -File sestavit.ps1` vytvoří `dist\SiDi-CardKit.exe`. Skript čeká Rust `x86_64-pc-windows-gnu` s komponentou `llvm-tools` ve složce `.toolchain` (podsložky `rustup` a `cargo`) a `llvm-ar.exe` zkopírovaný jako `.toolchain\bin\dlltool.exe`. S verzí pro MSVC by mělo stačit `cargo build --release`, vyzkoušené to není.

## Buy me a coffee / Kup mi kafe

SiDi CardKit is free, with no ads and no sign-up. If it helped you, you can buy the author a coffee. / SiDi CardKit je zdarma, bez reklam a bez registrace. Když ti pomohl, můžeš autorovi koupit kafe.

**[☕ Buy me a coffee / Kup mi kafe](https://ko-fi.com/zxray)** · [PayPal](https://www.paypal.com/paypalme/VaclavMoravek)

by WMS · author of [ZXRay](https://zxray.win) / autor [ZXRay](https://zxray.win)

## Credits / Poděkování

- Cores, menu and firmware: [ManuFerHi/SiDi-FPGA](https://github.com/ManuFerHi/SiDi-FPGA), [mist-devel](https://github.com/mist-devel), [jotego](https://github.com/jotego) and other core authors. They are downloaded from their repositories and keep their own licences.
- MRA conversion follows [mist-devel/mra-tools-c](https://github.com/mist-devel/mra-tools-c); its test files are in `tests/mra`.
- Rust libraries: `THIRD-PARTY-LICENSES.txt`.

SiDi CardKit is released under the [MIT License](LICENSE). / SiDi CardKit je pod [licencí MIT](LICENSE).

This is an independent project, not affiliated with the authors of SiDi. / Nezávislý projekt, s autory SiDi není nijak spojený.
