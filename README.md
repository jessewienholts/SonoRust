# SonoRust

Een Sonos-controller voor Windows 11 in Rust, volledig te bedienen met het toetsenbord en NVDA.
Start `SonoRust.exe`. Druk op F1 voor de sneltoetsen.

## Wat er in zit

- Speakers vinden, samen kiezen, en het volume per speaker of voor de hele groep wijzigen.
- Zien wat er nu speelt: titel, artiest, zender en bitrate. De bitrate komt van de zender zelf, want Sonos meldt hem
  niet. Spotify geeft hem niet door.
- Speakers die spelen worden vanzelf gekozen. Speelt er niets, dan zijn alle speakers gekozen. Kies je zelf, dan blijft
  die keuze staan tot je op F5 drukt.
- Sonos-favorieten toevoegen en verwijderen. Ze staan in je Sonos-systeem, dus elke Sonos-app ziet ze.
- Bij speakers met een batterij, zoals de Roam, het batterijpercentage en of ze aan het laden zijn.
- Bronnen openen en afspelen: Sonos-favorieten, afspeellijsten, muziekbibliotheek en radiozenders.
- Muziekdiensten openen, doorzoeken en afspelen, zoals Sonos Radio, TuneIn en Spotify. Bij diensten
  met een account log je een keer in via je browser.
- Muziekdiensten vastzetten bovenaan de bronnen of eruit halen, met Control+K.
- Veelgebruikte bronnen bovenaan. Wat je opent telt mee, en een dienst die je een keer hebt geopend blijft
  in de lijst staan.
- PLS- en M3U-bestanden en adressen van radiostreams openen en bewaren in Mijn radiostreams.
- Vorige en volgende lopen bij radio door de zenders in de lijst waaruit je de zender startte.
- De wachtrij bekijken, een nummer starten, toevoegen of verwijderen, en shuffle.
- Instellingen per speaker: bas, hoge tonen, loudness, statuslampje en knoppen blokkeren.
- Het geluid van een app of van de hele pc naar de gekozen speakers sturen. De lijst toont vanzelf welke apps
  geluid maken. Tijdens een stream klinkt de app alleen op de speakers. De schermlezer blijft op de pc.

Je radiostreams en hoe vaak je een bron opent staan in `.sonorust\bronnen.json` in je gebruikersmap.
Inloggegevens van diensten staan versleuteld in `.sonorust\diensten.dat` in je gebruikersmap. Alleen je
eigen Windows-account op deze pc kan ze lezen. Je wachtwoord komt niet bij SonoRust terecht. Een dienst
moet ook in de Sonos-app zijn toegevoegd, want de speakers spelen af met het account dat daar gekoppeld is.

De koppeling met muziekdiensten volgt de werkwijze van [SoCo](https://github.com/SoCo/SoCo),
[noson](https://github.com/janbar/noson) en
[node-sonos-ts](https://github.com/svrooij/node-sonos-ts).
Tijdens een stream zet SonoRust het volume van de app in de Windows-mixer bijna op nul en versterkt het de
opname evenveel. Daarna komt het volume terug. Sluit SonoRust onverwacht af, start het dan opnieuw: het
herstelt het volume dan vanzelf.

## Bouwen

Nodig: Rust, Visual Studio 2022 Build Tools (C++), LLVM, CMake en Ninja. Bouw vanuit een Developer
PowerShell met `cargo build --release`. Staat het project in een map met een lang pad, zet dan
`CARGO_TARGET_DIR` op een korte map, anders kan de linker de uitvoer niet openen.

## Hergebruikte code

`crates/airtandem-audio` en `crates/airtandem-upnp` komen uit
[AirTandem](https://github.com/kieranlittle667/airtandem) (commit ada8b44), onder de MIT-licentie.
Zie `licenses/AirTandem-MIT.txt`. `sonos.rs`, `quiet.rs` en kleine aanpassingen in andere bestanden zijn voor SonoRust
toegevoegd.
