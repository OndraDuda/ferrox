# Co je nového ve Ferroxu

Nejnovější verze je nahoře. Text pod nadpisem verze se ukáže v Nastavení → Aktualizace
a jako popis vydání na GitHubu (OndraDuda/ferrox-releases).

## 0.10.0
- Konec bílého probliknutí: při kliknutí na odkaz, otevření karty i startu zůstane vidět předchozí obsah, dokud nová stránka nemá co ukázat
- Navštívené weby se načítají z disku: obrázky, styly a skripty se po dalším spuštění Ferroxu nestahují znovu (Servo si je dřív pamatovalo jen do zavření)
- Nová karta je hotová hned, bez postupného naskakování
- Ferrox v klidu skoro nezatěžuje procesor: lišta dřív překreslovala neviditelný proužek načítání pořád dokola
- Připojování dopředu: když píšeš známou adresu nebo najedeš na odkaz, Ferrox se k serveru připojí ještě před kliknutím (jde vypnout v Nastavení → Rychlost)
- Rychlejší spojení se servery: adresa serveru se zjišťuje jen jednou, IPv4 a IPv6 se zkouší souběžně a malé požadavky nečekají na odeslání
- Rychlejší start: blokování reklam se připravuje na pozadí a jednotlivé části se spouštějí souběžně
- Historie a nastavení se ukládají na pozadí, takže pomalý disk už okno nezasekne
- Windows: YouTube, vyhledávání a další weby v systémovém enginu mají stránku připravenou předem, blokování reklam nezdržuje jejich styly a písma a paměť spravuje rychlejší mimalloc
- Oprava: weby bez vlastních barev měly v tmavém režimu v Servu skoro bílý text na bílém pozadí a tmavá políčka
- Nastavení → Rychlost: smazání mezipaměti stránek; vymazání historie teď smaže i ji

## 0.9.0
- Lišta záložek pod adresním řádkem (Ctrl+Shift+B): složky se rozbalí přímo v liště, prostřední tlačítko otevře záložku na pozadí
- Nová stránka Záložky: hledání, přejmenování, složky a pořadí
- Záložky z Chromu, Edge, Brave, Opery a Vivaldi převezmeš jedním kliknutím i se složkami; z ostatních prohlížečů přes soubor HTML. Do souboru HTML jdou i uložit jako záloha
- Oprava (Linux): zkratky s Ctrl+Shift (Ctrl+Shift+T, Ctrl+Shift+N…) fungují i ze stránky v Servu

## 0.8.0
- Hledání rovnou na webu: napiš „!yt lopata“ a otevře se YouTube, „!w Ostrava“ Wikipedie. Funguje i na nové kartě, celý seznam je v Nastavení → Vyhledávání
- Adresní řádek počítá: „200+21%“, „(12+8)*3“ – výsledek se ukáže vpravo a jedním klikem je ve schránce
- Když píšeš web, který už máš otevřený, Shift+Enter přepne na jeho kartu
- Přiblížení stránky se pamatuje pro každý web a v adresním řádku je vidět, kolik je to procent (klik = zpět na 100 %)
- Čistý odkaz: Ctrl+Shift+C nebo klik na zámek zkopíruje adresu bez sledovacích parametrů (utm, fbclid, si…)
- QR do mobilu (nabídka karty): namíříš telefon na obrazovku a stránka se otevře v něm
- Přeložit stránku do češtiny (nabídka karty, přes Překladač Google)
- Video v malém okně nad ostatními programy (Alt+P, weby v systémovém enginu)
- Oprava: po kliknutí na odkaz na nové kartě se v adresním řádku hned ukáže nová adresa

## 0.7.0
- Uspávání karet: karta, kterou jsi hodinu neotevřel, uvolní paměť. V liště zůstane a po kliknutí se načte znovu na stejném místě. Neuspí se připnutá karta, hrající zvuk, rozepsaný formulář ani běžící stahování (Nastavení → Paměť)
- Rychlý start i s desítkami karet: při obnovení karet z minula se načte jen ta poslední, ostatní až po kliknutí
- Připnuté karty: zůstávají vlevo jako ikona, nejdou omylem zavřít a otevřou se při každém spuštění
- Nabídka karty (pravé tlačítko na kartě): připnout, obnovit, zdvojit, ztlumit, uspat, do nového okna, zavřít ostatní, zavřít karty vpravo
- Ikona reproduktoru na kartě, ze které jde zvuk; kliknutím ji ztlumíš (Windows a Linux)
- Odkaz z jiné aplikace se otevře jako nová karta v běžícím Ferroxu, ne v dalším okně
- Nové okno (Ctrl+N)
- Oprava: dvě otevřená okna Ferroxu si už nepřepisují historii, záložky, hesla a nastavení
- Oprava (Linux): v systémovém enginu jde otevřít víc karet než jedna
- Anonymní okno už nestahuje ikony webů z cizího serveru
- Oprava: Ctrl+D (záložka), Ctrl+H (historie) a Ctrl+J (stažené) fungují i ze stránky v systémovém enginu

## 0.6.0
- Okno přes Tor (Alt+Shift+N, pravým tlačítkem na ikonu anonymního okna, nebo Nastavení → Soukromí): anonymní okno, které posílá veškerý provoz přes síť Tor. Tor je přímo ve Ferroxu (Arti, napsaný v Rustu), nic se neinstaluje; fungují i adresy .onion
- Okno přes Tor hlídá úniky: adresy se překládají až v Toru, WebRTC neprozradí IP, ikony webů se nestahují a nic se neukládá. Stav připojení ukazuje odznak „Tor“ v liště, na nové kartě je odkaz na ověření připojení
- Nový, klidnější vzhled: písmo Geist, tmavě šedé plochy, pilulková tlačítka a jeden modrý akcent místo oranžových přechodů a září – lišta, nová karta, Historie, Stažené, Hesla, Štíty, Nastavení, hledání na stránce i rozbalovací nabídky
- Karty jdou přetáhnout myší na jiné místo v liště; kartu vytaženou dolů do stránky (nebo nad okno) Ferrox otevře v novém okně
- Prostřední tlačítko nebo Ctrl+klik na odkaz otevře novou kartu na pozadí hned vedle té aktuální (Ctrl+Shift+klik rovnou do ní přepne) – nově i v Servu
- Kolečko myši nad kartami přepíná karty
- Gesta myší na Windows: podržet pravé tlačítko a táhnout ← zpět, → vpřed, ↑ nová karta, ↓ obnovit (krátký pravý klik dál otevře obvyklou nabídku)
- Nastavení: přehled ovládání myší
- Čtečka článků (F9 nebo ikona v adresním řádku): jen text článku bez reklam a menu, větší/menší písmo, světlý i tmavý vzhled a odhad doby čtení
- Nová karta ukazuje „Často navštěvované“ weby za poslední měsíc (bez těch, co už máš v záložkách; v anonymním okně nic)
- Prostřední tlačítko na Obnovit zdvojí kartu
- Tisk stránky (Ctrl+P) v systémovém enginu
- Nastavení: nová karta Soukromí s rychlým otevřením anonymního okna a okna přes Tor
- Okno přes Tor na macOS potřebuje macOS 14 nebo novější

## 0.5.5
- Servo: ikony jsou zase vidět – mikrofon, Lens a klávesnice ve vyhledávání Googlu, šipky u „Související otázky“ a další ikony, které dřív vycházely černé (na tmavém webu neviditelné)
- Servo: Google ukazuje i pravý panel se zdroji u „Přehledu od AI“ a rozložení karet výsledků sedí (container queries na vnitřních prvcích)
- Servo: správné barvy pozadí při najetí myší a u vypnutých tlačítek (dopočítání `color-mix()` a `rgb(from …)`, když je engine neumí)

## 0.5.4
- Servo: opravené rozložení výsledků Googlu – výsledky a vyhledávací pole už nevjíždějí pod levý panel
- Servo: weby, které rozvržení řídí podle šířky stránky přes CSS container queries na celé stránce, se zobrazí stejně jako v Chrome

## 0.5.3
- Najít na stránce (Ctrl+F): lišta s počtem výsledků, Enter / Shift+Enter nebo F3 přeskakuje mezi výsledky; hledá bez ohledu na velikost písmen i diakritiku („skola“ najde „škola“) – v Servu i v systémovém enginu
- Při spuštění pokračovat tam, kde jsem skončil: v Nastavení → Při spuštění se dá zapnout obnovení karet z minula (karty se ukládají průběžně, přežijí i pád nebo vypnutí počítače)
- Anonymní okno se na Windows otevírá výrazně rychleji (InPrivate ve sdíleném profilu WebView2, nezakládá se nový profil)
- Nastavení: přehled všech klávesových zkratek

## 0.5.2
- Servo: plynulé posouvání kolečkem myši – stránka se místo skoků plynule dorolí (jako v Chrome a Firefoxu), stejně rychle při 60 i 144 Hz
- Servo: posun kolečkem odpovídá ostatním prohlížečům (~120 px na zub) a rychlé točení se sčítá
- Touchpad a Magic Mouse posouvají dál přesně podle prstů

## 0.5.1
- macOS: opravené zvětšování a zmenšování okna – stránka se při tažení za okraj už nenatahuje ani neposkakuje a po změně velikosti sedí přesně do okna
- macOS: zelené tlačítko (celá obrazovka) – po návratu z celé obrazovky se lišta vrátí na místo
- macOS: dvojklik na lištu funguje spolehlivě a řídí se nastavením systému (zvětšit / minimalizovat / nic)

## 0.5.0
- Anonymní okna (Ctrl+Shift+N nebo tlačítko s brýlemi v liště): historie, cookies, přihlášení a data webů se neukládají a po zavření okna zmizí; fialová lišta a odznak „Anonymní“
- Ctrl+Shift+T znovu otevře naposledy zavřenou kartu
- Ctrl+1 až Ctrl+9 přepíná karty podle pořadí (na české klávesnici i Ctrl+ě, š, č…; Ctrl+9 = poslední karta)

## 0.4.2
- Lepší blokování reklam: přidané roční seznamy uBlock Origin (2024–2026) – výrazně víc zachycených reklam
- Ochrana před podvodnými a škodlivými weby (falešné výhry, malware, phishing) a před těžbou kryptoměn ve stránce
- Pokročilá pravidla uBlock Origin (:has-text, :upward, :style, :remove…) – schová i sponzorované příspěvky a reklamy bez vlastní třídy
- Opravné seznamy „unbreak“ a „quick fixes“ – méně webů rozbitých blokováním
- Nová volba ve Štítech: skrývat lišty se souhlasem s cookies
- macOS: aktualizace funguje i když Ferrox běží přímo z DMG – nová verze se nainstaluje do Aplikací

## 0.4.1
- Animace v Servu v plné obnovovací frekvenci monitoru (např. 144 Hz místo 60)
- Servo: dekorativní nekonečné animace na pozadí se zastaví (pohyblivá pozadí, aurora) – stránky se nesekají, úvodní animace a animace při najetí zůstávají (např. qrstv.eu)
- Weby s velkými animacemi kreslenými do canvasu (částice, 3D pozadí) se otevřou v systémovém enginu – v Servu by se sekaly (např. jessimka.com)
- Tmavý režim webů i v enginu Servo (Nastavení → Vzhled webů: tmavý / světlý)
- Stránka, která v Servu nefunguje (chyby JavaScriptu, prázdná stránka), se sama přepne do systémového enginu
- Weby s moderním CSS, které Servo zatím neumí (barvy z Tailwindu 4, :has(), @container…), se otevřou rovnou v systémovém enginu – žádný rozházený design
- Karty na pozadí v systémovém enginu uvolní část paměti
- Servo se webům představuje jako Firefox (má z něj JavaScript i CSS) – méně webů ukazuje „nepodporovaný prohlížeč“
- Servo: doplněné chybějící funkce prohlížeče (ResizeObserver, requestIdleCallback, kopírování do schránky, checkVisibility) – funkční menu a tlačítka na víc webech
- Video, které Servo neumí přehrát, se otevře v systémovém enginu
- Matematické vzorce (MathML) a rychlejší načítání moderních webů (přednačítání JS modulů)

## 0.3.5
- Nastavení → Aktualizace: verze, ruční kontrola, automatické aktualizace (zapnout / vypnout)
- Historie aktualizací – kdy se nainstalovala která verze
- Přehled „Co je nového“ u každé verze (i v nabídce aktualizace)

## 0.3.4
- Plynulé animace v enginu Servo (dřív se sekaly a prvky zůstávaly napůl rozmazané)
- Našeptávání v adresním řádku: weby, stránky a dřívější hledání z historie („you“ → youtube.com)

## 0.3.3
- Rychlejší start: zkompilovaná pravidla blokování reklam se ukládají na disk
- Menší zátěž procesoru: nečinné stránky a okno na pozadí / minimalizované skoro nic nedělá
- Servo využívá víc jader procesoru, méně paměti na historii Zpět/Vpřed
- Maximální optimalizace kompilace (plná LTO, instrukce AVX2)
- Výsledky Googlu, Bingu, DuckDuckGo a Seznamu se otevírají v systémovém enginu (správné rozložení)

## 0.3.2
- Automatické aktualizace – Ferrox si novou verzi stáhne sám a nabídne tlačítko Aktualizovat
- Viditelný přechodový a obrysový text v enginu Servo (např. nadpis na qrstv.eu)

## 0.3.1
- Oprava sestavení pro Windows

## 0.3.0
- Okno bez systémového pruhu – karty až úplně nahoře, vlastní tlačítka okna
- Stránka se po maximalizaci / celé obrazovce přizpůsobí velikosti okna
