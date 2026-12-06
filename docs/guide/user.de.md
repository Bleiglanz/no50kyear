# Benutzerhandbuch (0.9)

No50kyear hält Ihre Daten in Tabellen, die Sie selbst bauen – ohne zu
programmieren – und in denen mehrere Personen gleichzeitig arbeiten;
jede sieht und ändert, was sie darf.

Dieses Handbuch folgt den Seiten. Wörter in „Anführungszeichen“ stehen
so auf den Seiten.

## Die Teile

- Eine **Organisation** hat eigene Rollen und ihre Arbeitsbereiche.
- Ein **Arbeitsbereich** ist ein Datenbestand mit seinen Mitgliedern.
  Alles Folgende liegt in einem Arbeitsbereich.
- Eine **App** ist eine Gruppe von Tabellen, mit Symbol und Farbe.
- Eine **Tabelle** hat **Felder** (ihre Spalten) und **Datensätze**
  (ihre Zeilen).
- Eine **Ansicht** ist eine Art, eine Tabelle anzusehen: welche Spalten,
  in welcher Reihenfolge, wie gefiltert und gruppiert.

Jede Tabelle, jedes Feld und jede Ansicht hat einen Namen für Menschen
und einen internen Namen (Buchstaben, Ziffern, Unterstriche), den
Adressen und die API verwenden. Der Name lässt sich jederzeit ändern;
der interne Name auch, aber gespeicherte Links führen dann ins Leere.

## Anfangen

Melden Sie sich an. Die Startseite listet Ihre Arbeitsbereiche. Wer eine
Organisation verwaltet, kann dort einen Arbeitsbereich anlegen und das
Beispiel „Inventory“ installieren, um sich umzusehen: Artikel,
Kategorien, Lagerorte, Lieferanten, Bestellungen, Bestellpositionen und
Lagerbewegungen. Seine Bestellungen haben ein Board nach ihrem Status
(„By state“), einen Kalender ihrer Liefertermine („Deliveries“) und ein
Drucklayout („Purchase order“); seine Lagerorte drucken eine
„Stock list“. Das Beispiel ist auf Englisch angelegt; Tabellen und Felder
haben deutsche Namen.

Die Seite eines Arbeitsbereichs zeigt seine Suche, Ihre Lesezeichen, was
sich zuletzt geändert hat – die neuesten Änderungen an Datensätzen, die
Sie lesen dürfen, jede mit einem Link zu ihrem Datensatz, und „Historie
des Arbeitsbereichs“ für alle –, die neuesten Dateien des
Dokumentenbereichs in Ordnern, die Sie sehen, und seine Apps.

Name, Sprache (Deutsch oder Englisch), Zeitzone und Passwort stehen
unter Ihrem Namen oben rechts.

### Sicher anmelden

Auf derselben Seite („Ihr Konto“):

- **„Zweiter Schritt bei der Anmeldung“**: „Einrichten“ zeigt ein Bild,
  das Sie mit einer Authenticator-App auf Ihrem Telefon scannen (Aegis,
  FreeOTP, Google Authenticator, ein Passwortmanager …). Geben Sie den
  sechsstelligen Code der App ein und „Einschalten“. Von da an fragt die
  Anmeldung nach Ihrem Passwort und dann nach dem aktuellen Code. Sie
  bekommen einmalig zehn Wiederherstellungscodes: Jeder meldet Sie einmal
  ohne die App an – bewahren Sie sie sicher auf. „Neue
  Wiederherstellungscodes“ (mit einem Code der App) ersetzt sie;
  „Ausschalten“ (mit Ihrem Passwort) beendet den zweiten Schritt. Das
  Einschalten meldet Sie in allen anderen Browsern ab.
- **„Wo Sie angemeldet sind“** listet jeden Browser, der mit Ihrem Konto
  angemeldet ist, mit Adresse und letzter Nutzung. „Abmelden“ beendet
  einen davon, „Überall sonst abmelden“ alle außer diesem. Sehen Sie
  einen, den Sie nicht kennen, melden Sie ihn ab und ändern Sie Ihr
  Passwort.

Telefon und Wiederherstellungscodes verloren? Wer die Installation
betreibt, kann den zweiten Schritt für Sie ausschalten
(Betriebshandbuch, „Administrator accounts“).

**Single Sign-on** (ab 1.0): Nutzt die Installation einen Anmeldedienst
Ihrer Firma, hat die Anmeldeseite einen zweiten Knopf, „Anmelden mit …“.
Er führt zu diesem Dienst und angemeldet zurück. Beim ersten Mal wird Ihr
Konto hier über Ihre E-Mail-Adresse gefunden (der Dienst muss sie als
geprüft melden), danach allein über den Dienst; haben Sie noch kein
Konto, legt die Installation vielleicht eines an oder verlangt eine
Einladung. Der zweite Schritt dieser Seite wird dann nicht gefragt: Der
Dienst hat seinen eigenen. Manche Installationen lassen nur ihre
Administratoren mit Passwort anmelden.

## Datensätze ansehen

Öffnen Sie eine App, dann eine Tabelle. Sie sehen ihre erste Ansicht als
Raster.

- **Sortieren:** Klicken Sie auf einen Spaltenkopf; noch einmal für die
  andere Richtung. Eine Auswahl wird nach der Reihenfolge ihrer Optionen
  geordnet, eine Person nach dem Namen, ein verknüpfter Datensatz nach
  seiner Bezeichnung. Bis zu drei Sortierschlüssel lassen sich in den
  Einstellungen der Ansicht festlegen.
- **Suchen:** Das Feld über dem Raster findet die Datensätze, die Ihre
  Wörter in einem durchsuchbaren Feld haben. Ein Wort darf der Anfang
  eines Wortes sein; ab drei Buchstaben wird auch Text mitten im Wort
  gefunden („olt“ findet „Bolt“). Das Suchfeld auf der Seite des
  Arbeitsbereichs durchsucht alle Tabellen.
- **Filtern:** Wählen Sie ein Feld, einen Vergleich („enthält“, „ist“,
  „größer als“ …) und einen Wert. „Weitere Bedingungen …“ öffnet den
  Filter-Baukasten, in dem Bedingungen mit „Alle davon“ und „Eine
  davon“ verbunden werden.
- **Gruppen:** Eine Ansicht kann ihre Datensätze in Gruppen zeigen (nach
  bis zu zwei Feldern), jede mit ihrer Anzahl und den Summen der
  Fußzeile.
- **Fußzeile:** Anzahl der Datensätze und je Spalte: ausgefüllt, Summe,
  Durchschnitt, kleinster, größter Wert.
- **Gespeicherte Ansichten** sind die Reiter über dem Raster. Was Sie
  sortiert, gefiltert und gruppiert haben, steht in der Adresse der
  Seite: Sie können sie als Lesezeichen ablegen oder verschicken.
  Administratoren speichern sie als Ansicht („⚙“).
- **Spalten durch Ziehen** (seit 1.3, Administratoren): Ziehen Sie den
  rechten Rand eines Spaltenkopfs, um die Spalte schmaler oder breiter zu
  machen, einen Kopf auf einen anderen, um die Spalte dorthin zu
  verschieben. Beides wird sofort in der Ansicht gespeichert, wie es ihre
  Einstellungen täten.
- **Berechnete Spalten einer Ansicht** (seit 1.3, Administratoren): In
  den Einstellungen der Ansicht öffnet „Neue berechnete Spalte“ den
  Formel-Baukasten der berechneten Felder; die Spalte wird für jede Zeile
  aus den Feldern berechnet, die die betrachtende Person liest, nur in
  dieser Ansicht. Bis zu fünf je Ansicht. Sie wird nicht gespeichert,
  also nicht sortiert, gefiltert, in der Fußzeile summiert, exportiert
  oder über die API gegeben — das kann ein berechnetes Feld.

## Boards

Eine Ansicht kann statt eines Rasters ein Board sein (seit 0.2): eine
Spalte mit Karten für jeden Wert eines Feldes — einer einfachen Auswahl,
einer Person oder einer Verknüpfung zu einem Datensatz. Ein Administrator
macht eine Ansicht in ihren Einstellungen zum Board („Board“: das Feld
für die Spalten und wahlweise ein Zahlenfeld, das je Spalte summiert
wird). Die Karten zeigen die Spalten der Ansicht, die erste als Titel;
ein Klick auf den Titel öffnet den Datensatz.

Ziehen Sie eine Karte in eine andere Spalte, erhält der Datensatz den
Wert dieser Spalte — sofern Sie das Feld ändern dürfen. Ziehen Sie sie
nach oben oder unten, um die Karten zu ordnen; jedes Board behält seine
eigene Reihenfolge. Eine Spalte zeigt bis zu 100 Karten und sagt, wie
viele es noch gibt; filtern oder suchen Sie, um die anderen zu sehen.

## Kalender

Eine Ansicht kann statt eines Rasters ein Kalender sein (seit 0.2). Ein
Administrator wählt in den Einstellungen der Ansicht („Kalender“) das
Datums- oder Datum-Zeit-Feld, an dem ein Datensatz beginnt, wahlweise ein
Feld desselben Typs, an dem er endet, und wahlweise ein Feld mit
einfacher Auswahl, dessen Optionsfarben die Einträge bekommen. Jeder
Datensatz steht an den Tagen von seinem Beginn bis zu seinem Ende; einer
ohne Ende an einem Tag. Datum und Uhrzeit werden in Ihrer Zeitzone
gezeigt, die Uhrzeit am ersten Tag.

Der Kalender zeigt einen Monat oder eine Woche; die Pfeile gehen zurück
und weiter, „Heute“ kommt zurück. Die Adresse sagt, wo der Kalender
steht, ein Link darauf öffnet also denselben Monat. Ziehen Sie einen
Eintrag auf einen anderen Tag, verschieben sich Beginn und Ende um ebenso
viele Tage, eine Uhrzeit bleibt — sofern Sie beide Felder ändern dürfen.
Das „+“ eines Tages öffnet einen neuen Datensatz mit diesem Tag als
Beginn. Ein Monat oder eine Woche zeigt bis zu 500 Datensätze; filtern
Sie, um die anderen zu sehen.

Seit 0.4 kann der Beginn ein **Termin**-Feld sein, das Beginn und Ende in
einem ist: Der Eintrag steht an jedem Tag des Termins (einer, der um
Mitternacht endet, nicht am nächsten Tag). Der letzte Tag eines Eintrags
mit Ende hat am rechten Rand einen Griff: Ziehen Sie ihn auf einen anderen
Tag, endet der Eintrag dort, zur selben Uhrzeit — ein Ende vor dem Beginn
wird abgelehnt.

## Gantt-Diagramme (ab 0.6)

Eine Ansicht kann ein Gantt-Diagramm sein. Eine Administratorin wählt in
den Einstellungen der Ansicht („Gantt-Diagramm“), wo die Balken beginnen
– ein Datums-, Datum-Zeit- oder Termin-Feld – und wahlweise, wo sie
enden, ein Zahlenfeld, das sagt, wie viel eines Datensatzes erledigt ist
(0 bis 100, als dunklerer Teil des Balkens gezeichnet), eine Verknüpfung
der Tabelle mit sich selbst, auf deren Datensätze ein Datensatz wartet
(eine Verknüpfung zu einem Datensatz oder eine Liste von vielen zu
vielen), ein Feld, nach dem die Zeilen gruppiert werden (eine einfache
Auswahl, ein Benutzer oder eine Verknüpfung zu einem Datensatz), und eine
einfache Auswahl, deren Farben die Balken bekommen.

Jeder Datensatz ist eine Zeile mit einem Balken von seinem ersten bis zu
seinem letzten Tag; heute ist eine rote Linie. „Tage“, „Wochen“ und
„Monate“ ändern den Maßstab, die Pfeile gehen zurück und weiter, und die
Adresse sagt, wo das Diagramm steht. Ein Diagramm zeigt bis zu 300
Datensätze; ein Filter zeigt die anderen.

Wer die Daten ändern darf, zieht einen Balken zur Seite, um ihn zu
verschieben – Beginn und Ende rücken um ebenso viele Tage –, und zieht
seinen rechten Rand, um sein Ende zu ändern; ein Ende vor dem Beginn
wird abgelehnt. Wer die Verknüpfung ändern darf, zieht den Punkt hinter
einem Balken auf einen anderen Balken: Dieser wartet dann auf den
ersten, und ein Pfeil zeigt es. Ein Klick auf einen Pfeil nimmt diese
Abhängigkeit weg. Mit einer Verknüpfung zu einem Datensatz wartet ein
Datensatz nur auf einen anderen, und ein neuer Pfeil ersetzt den alten.
Ein Klick auf einen Balken oder einen Namen öffnet den Datensatz. Ein
Gantt-Diagramm kann wie jede Ansicht eine Komponente einer Seite sein.

Seit 1.2: Ein Ja/Nein-Feld kann Datensätze zu **Meilensteinen** machen
(eine Raute auf ihrem Beginn); ein **geplanter Beginn** (und ein
geplantes Ende) vom Typ des Beginns wird als dünne Linie unter dem
Balken gezeichnet, so sehen Sie, wie weit sich eine Aufgabe verschoben
hat; und „Den kritischen Pfad markieren“ umrandet rot die Datensätze,
durch Abhängigkeiten verbunden, die keinen Tag Luft bis zum letzten Ende
haben — ein Tag später für einen von ihnen ist ein Tag später für das
Ende. Er wird aus den gezeigten Datensätzen berechnet; nichts wird für
Sie eingeplant.

## Karten (ab 0.6)

Eine Ansicht kann eine Karte sein. Eine Administratorin wählt in den
Einstellungen der Ansicht („Karte“) das Ortsfeld, dessen Orte gezeigt
werden, und wahlweise eine einfache Auswahl, deren Farben die Punkte
bekommen. Jeder Datensatz der Ansicht mit einem Punkt in diesem Feld ist
ein Punkt auf der Karte, so wie Sie ihn lesen dürfen; Datensätze, die
beim aktuellen Maßstab nahe beieinander liegen, sind ein Kreis mit ihrer
Zahl – ein Klick darauf zoomt hinein. Ein Klick auf einen Punkt zeigt die
Spalten der Ansicht (die erste als Titel) und „Öffnen“ öffnet den
Datensatz. Die Karte zeigt zuerst alle Punkte und holt dann bei jeder
Bewegung, was zu sehen ist. Sie liest bis zu 5.000 Datensätze; ein
Filter zeigt die anderen.

Eine Karte braucht Kartenkacheln, die der Betrieb einrichtet (siehe die
Betriebsanleitung, `[map]`). Ohne sie listet die Ansicht stattdessen die
Adressen und Koordinaten der Datensätze in einer Tabelle auf. Eine Karte
kann eine Komponente einer Seite sein.

## Galerien, Diagramme und Pivot-Tabellen

Seit 0.4 kann eine Ansicht auch eines davon sein; ein Administrator legt
es in den Einstellungen der Ansicht fest. Jede liest die Datensätze, die
der Filter der Ansicht übrig lässt, so wie Sie sie lesen dürfen, wie das
Raster der Ansicht.

- Eine **Galerie** zeigt für jeden Datensatz eine Karte: oben das erste
  Bild eines Datei- oder Unterschriftsfeldes („Bild aus“), die erste
  Spalte der Ansicht als Titel und die anderen Spalten darunter. Eine
  Karte öffnet den Datensatz. Eine Galerie zeigt die ersten 200
  Datensätze.
- Ein **Diagramm** hat für jeden Wert eines Feldes („Ein Zeichen für jeden
  Wert von“) einen Balken, einen Punkt einer Linie oder ein Tortenstück,
  so groß wie die Anzahl seiner Datensätze oder die Summe, der
  Durchschnitt, der kleinste oder größte Wert eines Zahlenfeldes
  („Größe“). Mit der Maus über einem Zeichen erscheint sein Wert; „Als
  Tabelle“ darunter hat dieselben Zahlen mit der Summe. Balken und Linie
  zeichnen die ersten 50 Gruppen, eine Torte die ersten 12 und nur, was
  größer als null ist. Seit 1.2 kann ein Diagramm auch eine **Fläche**,
  ein **Trichter** (die Gruppen in ihrer Reihenfolge, zentriert),
  **gestapelte Balken** oder eine **Heatmap** sein (jede Gruppe nach
  einem zweiten Feld aufgeteilt, „Aufgeteilt nach“: ein Teil des Balkens
  oder eine Zelle, die umso dunkler ist, je mehr sie hat), ein
  **Streudiagramm** (jede Gruppe ein Punkt an ihrer Größe quer und einer
  zweiten Größe nach oben) oder ein **Tacho** (die Summe der Ansicht
  gegen ein Ziel, das Sie eintragen).
- Eine **Pivot-Tabelle** hat die Werte eines Feldes untereinander und
  eines anderen nebeneinander, und in jeder Zelle die Anzahl der
  Datensätze mit beiden, oder die Summe, den Durchschnitt, den kleinsten
  oder größten Wert eines Zahlenfeldes — mit der Summe jeder Zeile, jeder
  Spalte und aller. Die Summen werden aus den Datensätzen selbst
  berechnet: Der Durchschnitt einer Zeile ist der ihrer Datensätze, nicht
  der ihrer Zellen. Datensätze ohne Wert eines Feldes stehen in einer
  Zeile oder Spalte „(ohne)“. Bis zu 40 Spalten werden gezeigt.

## Während andere arbeiten

Eine Seite, die eine Tabelle zeigt, folgt dem, was andere ändern (seit
0.2). Eine Zeile, die jemand anderes geändert hat, wird von selbst
ersetzt. Neue Datensätze werden nicht in Ihre Seite geschoben: eine Zeile
über dem Raster sagt, dass sich die Tabelle geändert hat, und bietet den
aktuellen Stand an. Ist das Formular eines Datensatzes offen und der
Datensatz ändert sich inzwischen, sagt das Formular das und bietet an,
ihn neu zu laden — ein älteres Formular zu speichern wird ohnehin
abgelehnt.


### Kommentare, Erwähnungen, Lesezeichen (seit 0.4)

- **Kommentare:** Unter dem Formular eines Datensatzes liest jeder, der
  den Datensatz lesen darf, seine Kommentare und kann einen schreiben —
  auch wer nur liest. Einen Kommentar entfernt, wer ihn geschrieben hat,
  oder ein Administrator; geändert werden Kommentare nicht. Ein Kommentar
  ist genau für die sichtbar, die seinen Datensatz lesen dürfen: Ändern
  sich die Regeln, ändert sich auch, wer ihn sieht.
- **Erwähnungen:** „Jemanden erwähnen“ unter dem Kommentar listet die
  Mitglieder des Arbeitsbereichs; wer angekreuzt ist, wird benachrichtigt.
  Es gibt kein `@` zu tippen.
- **Benachrichtigungen:** „Benachrichtigungen“ oben, mit der Zahl der
  ungelesenen, listet, wer Sie wo erwähnt hat, mit dem Kommentar — oder
  nur, dass Sie erwähnt wurden, wenn Sie den Datensatz nicht öffnen
  dürfen. „Öffnen“ führt zum Datensatz und markiert sie als gelesen. Mit
  einem Mailserver kommt jede Erwähnung auch per Mail: wer, in welchem
  Arbeitsbereich und welcher Tabelle, und der Link — nichts vom Datensatz
  oder vom Kommentar.
- **Lesezeichen:** „☆ Lesezeichen“ oben behält die Seite, auf der Sie
  sind, so wie sie ist — eine Ansicht mit Filter, Suche und Reihenfolge,
  einen Datensatz, eine Seite mit ihren Parametern — unter ihrem Titel.
  Ihre Lesezeichen stehen auf der Startseite des Arbeitsbereichs;
  niemand sonst sieht sie. Ein Lesezeichen ist nur eine Adresse: was es
  zeigt, wird beim Öffnen entschieden.

## Datensätze ändern

Ob Sie das Folgende sehen, hängt von Ihrer Rolle und den Regeln der
Tabelle ab.

- **Im Raster:** Doppelklick auf eine Zelle (oder Enter), tippen, Enter.
  Escape lässt sie, wie sie war. Passt der Wert nicht – Buchstaben in
  einer Zahl –, sagt die Zelle das und behält ihren Wert.
- **Mehrere Zellen auf einmal:** Umschalt mit einer Pfeiltaste,
  Umschalt+Klick oder Ziehen mit der Maus markiert einen Bereich. Strg+C
  kopiert ihn als Text mit Tabulatoren, den eine Tabellenkalkulation so
  übernimmt; Strg+V fügt solchen Text ab der markierten Zelle ein (ein
  einzelner Wert, in einen Bereich eingefügt, kommt in jede seiner
  Zellen). Strg+D füllt die erste Zeile des Bereichs nach unten, Entf
  leert ihn, Strg+X kopiert und leert. Zellen, die Sie nicht ändern
  dürfen, Dateien, formatierter Text und Orte werden ausgelassen, und
  Einfügen legt keine Datensätze an: was über die letzte angezeigte Zeile
  hinausreicht, wird ausgelassen, und das Raster sagt es. Alles eines
  Einfügens wird zusammen gespeichert – passt eine Zelle nicht oder hat
  jemand anders einen Datensatz inzwischen geändert, wird nichts
  gespeichert, und die Zellen sind markiert. Höchstens 1 000 Zellen auf
  einmal.
- **Strg+Z** nimmt die letzte Änderung im Raster dieser Seite zurück,
  einmal, sofern niemand diese Datensätze inzwischen geändert hat.
- **Zeilen ankreuzen:** Umschalt+Klick auf ein Kästchen kreuzt alle
  Zeilen zwischen ihm und dem zuvor angekreuzten an.
- **Stehende Spalten:** Die erste Spalte bleibt beim seitlichen Blättern
  stehen; wie viele (keine bis drei), legt ein Administrator in den
  Einstellungen der Ansicht fest. Die Tasten stehen unter „Tastatur“
  unter dem Raster.
- **Im Formular:** „↗“ am Anfang einer Zeile öffnet den Datensatz rechts.
  „Speichern“ speichert das ganze Formular. Hat inzwischen jemand anders
  den Datensatz geändert, erfahren Sie das, und nichts wird
  überschrieben.
- **„Neuer Datensatz“** öffnet ein leeres Formular.
- **Löschen:** „×“ in der Zeile, oder mehrere Zeilen ankreuzen und die
  angekreuzten löschen. Ein Datensatz, auf den andere verweisen, bleibt –
  außer die Verknüpfung sagt etwas anderes (siehe „Verknüpfungen“).
- **„Alle ändern …“** setzt ein Feld aller Datensätze, die die Ansicht
  zeigt – mit Filter und Suche –, auf einen Wert, oder löscht sie alle,
  nachdem Sie ihre Anzahl bestätigt haben. Alles oder nichts, höchstens
  10 000.
- **„Duplizieren“** im Formular macht eine Kopie, mit oder ohne die
  Datensätze ihrer Listen.
- **Verlauf:** Der Reiter „Verlauf“ eines Datensatzes zeigt, wer wann was
  geändert hat, und kann einen früheren Wert zurückholen. Der
  Arbeitsbereich hat einen Verlauf von allem. Seit 1.2 holt ein
  Administrator einen gelöschten Datensatz aus dem Verlauf des
  Arbeitsbereichs oder seinem eigenen zurück: „Als neuen Datensatz
  zurückholen“ legt einen neuen Datensatz (mit neuer Nummer) aus den
  Werten an, die die Löschung bewahrt hat — eine Verknüpfung zu einem
  Datensatz, den es nicht mehr gibt, bleibt leer, Listen von
  Verknüpfungen werden nicht bewahrt.

## Feldtypen

Text, Langer Text, Formatierter Text, Zahl (exakte Dezimalzahlen),
Ja / Nein, Datum, Uhrzeit, Datum und Uhrzeit, Termin, Dauer, Auswahl, Mehrfachauswahl,
Auswahl aus einer Tabelle, Mehrfachauswahl aus einer Tabelle, E-Mail, Telefon,
Webadresse, Benutzer, Verknüpfung mit einem Datensatz, Liste verknüpfter
Datensätze, Datei, Mehrere Dateien, Unterschrift, Ort, Farbe, Symbol.

- Eine **Auswahl** hat Optionen, die Sie benennen, ordnen, einfärben, mit
  einem Symbol versehen (ein Emoji vor der Bezeichnung) und archivieren.
  Unter „Mehrere hinzufügen“ lassen sich mehrere neue Optionen auf einmal
  eingeben, eine je Zeile — oder, seit 1.3, als JSON-Liste von
  Bezeichnungen oder von Objekten mit `label`, `color` und `icon`
  (`["Klein", {"label": "Groß", "color": "red"}]`). Eine archivierte
  Option bleibt in den Datensätzen, die sie haben, und wird für neue nicht
  mehr angeboten.
- **E-Mail, Telefon und Webadresse** müssen wie eine aussehen.
- **Formatierter Text** (seit 0.2) wird im Formular des Datensatzes
  geschrieben, mit Knöpfen für fett, kursiv, unterstrichen,
  durchgestrichen, Überschriften, Absätze, Listen, Zitate und Links. Was
  bleibt: Absätze, zwei Ebenen von Überschriften, Listen, Zitate,
  vorformatierter Text, Zeilenumbrüche, fett, kursiv, unterstrichen,
  durchgestrichen und Code, und Links auf `http`-, `https`- und
  `mailto`-Adressen. Alles andere — Farben, Schriften, Bilder, Tabellen,
  Skripte — wird beim Speichern entfernt, ob es getippt, eingefügt,
  importiert oder über die REST-API geschickt wurde. Eine Zelle des
  Rasters, eine Karte und ein Kalendereintrag zeigen die Wörter ohne
  Formatierung; die Suche findet die Wörter, nicht die Formatierung.
  Nach formatiertem Text lässt sich nicht sortieren, gruppieren oder
  filtern. Ein Feld wird zu formatiertem Text, oder hört auf, es zu sein,
  nur solange seine Tabelle keine Datensätze hat.
- Ein **Ort** (seit 0.2) ist eine Adresse, ein Punkt oder beides. Das
  Formular des Datensatzes hat eine Zeile für die Adresse und zwei Felder
  für Breite und Länge in Grad (WGS 84; ein Komma statt des Punkts geht
  auch). Die Breite reicht von -90 bis 90, die Länge von -180 bis 180,
  und ein Punkt braucht beide. Hat Ihre Administration eine Karte
  eingerichtet (Betriebshandbuch, „Karten“), setzt ein Klick in die
  Karte daneben den Punkt. Eine Zelle zeigt `Adresse (Breite, Länge)`; so
  wird ein Ort auch exportiert und beim Import gelesen (die Adresse
  allein oder `Breite, Länge` allein geht auch). Die Suche findet die
  Adresse. Eine Ansicht kann fragen, ob ein Ort „gesetzt“ oder „leer“
  ist; nach einem Ort lässt sich nicht sortieren oder gruppieren, und er
  hat keinen Vorgabewert. Ein Feld wird zum Ort, oder hört auf, einer zu
  sein, nur solange seine Tabelle keine Datensätze hat.
- Ein **Termin** (seit 0.4) läuft von einem Beginn bis zu einem späteren
  Ende; das Ende selbst gehört nicht dazu, ein Termin kann also um 10:00
  enden und der nächste dann beginnen. Das Formular hat zwei Eingaben; in
  einer Zelle wird er in einer Zeile geschrieben, `15.7.2026 14:00 –
  15:30` (ein Ende nur mit Uhrzeit liegt am Tag des Beginns, oder am
  nächsten, wenn es nicht später ist: `22:00 – 02:00`), und so wird er in
  Ihrer Zeitzone gezeigt. Ein Export schreibt ihn als zwei Zeitpunkte in
  UTC mit `/` dazwischen, was ein Import zurückliest. In den
  Feldeinstellungen lässt sich verlangen, dass **keine zwei Termine sich
  überschneiden**, unter allen Datensätzen oder unter denen mit gleichem
  Wert eines anderen Feldes (derselbe Raum, dieselbe Person); ein
  Datensatz, dessen Termin einen anderen überschneiden würde, wird
  abgelehnt. Die Regel wird nach dem Speichern an den vorhandenen
  Datensätzen geprüft: Überschneiden sich schon zwei, sagt es das
  Strukturprotokoll, und die Regel gilt nicht. Das Feld, nach dem gezählt
  wird, behält Namen und Typ und kann nicht in den Papierkorb, solange
  die Regel es nennt. Nach einem Termin lässt sich sortieren (nach dem
  Beginn), in dieser Version nicht gruppieren oder filtern; er hat keinen
  Vorgabewert.
- Eine **Dauer** (seit 0.4) sind Stunden, Minuten und Sekunden, gezeigt
  als `1:30` (`0:00:45` mit Sekunden, `-0:10` rückwärts). Geschrieben wird
  sie als `1:30` oder `1:30:15` oder als Zahl mit Einheit: `90 min`,
  `1,5 h`, `2 h 15 min`, `1 Std. 30 Min.`, `2 Tage`; eine Zahl allein sind
  Stunden. Die REST-API schickt ganze Sekunden.
- Eine **Farbe** (seit 0.4) wird im Formular aus sechzehn gewählt oder als
  `#rrggbb` geschrieben (`#37d` ist kurz für `#3377dd`). Ein **Symbol**
  wird aus einer Reihe gezeichneter Symbole gewählt oder mit seinem
  deutschen oder englischen Namen geschrieben. Nach beiden lässt sich
  filtern („ist“, „ist leer“).
- Eine **Unterschrift** (seit 0.4) wird im Formular mit Maus, Stift oder
  Finger auf die Fläche gezeichnet; wenn der Strich endet, wird sie als
  Bild abgelegt, und Speichern legt sie in den Datensatz. „Leeren“
  beginnt neu. Sie wird wie eine Datei gehalten (nur ein PNG, das der
  Schreibende selbst gezeichnet hat) und als Bild gezeigt.
- Eine **Auswahl aus einer Tabelle** (seit 0.4) bietet Datensätze einer
  anderen Tabelle an: alle, oder die, die eine Ansicht davon zeigt (ihr
  Filter), und davon nur die **passenden** — deren Feld denselben Wert hat
  wie ein Feld dieses Datensatzes, etwa die Räume seines Gebäudes. Beides
  wird in den Feldeinstellungen festgelegt; die Felder müssen dieselbe
  Art eines einzelnen Werts halten (zwei Verknüpfungen: zur selben
  Tabelle). Angeboten wird nur, was Sie sehen dürfen, und ein Wert, der
  nicht angeboten wird, wird abgelehnt, auch über die REST-API; was ein
  Datensatz schon hält, bleibt, auch wenn es nicht mehr angeboten würde.
  Eine **Mehrfachauswahl aus einer Tabelle** ist dasselbe mit mehreren
  Datensätzen. Ein Wert wird mit der Bezeichnung des Datensatzes gezeigt
  und führt zu ihm; ein später gelöschter Datensatz bleibt als seine
  Nummer stehen. Sortieren, gruppieren und filtern lässt sich danach in
  dieser Version nicht.
- Ein **Benutzer**-Feld nennt ein Mitglied des Arbeitsbereichs.
- **Dateien** werden im Formular hochgeladen; Bilder bekommen ein
  Vorschaubild. Eine Datei sieht, wer einen Datensatz lesen kann, der
  sie hält.

## Verknüpfungen

Eine „Verknüpfung mit einem Datensatz“ zeigt von einer Tabelle auf einen
Datensatz einer anderen (oder derselben) Tabelle. Die andere Tabelle
bekommt von selbst eine „Liste verknüpfter Datensätze“. „Viele zu
viele“ macht auf beiden Seiten eine Liste.

- Im Formular wählen Sie den verknüpften Datensatz aus einer Liste mit
  Suchfeld; im Raster können Sie seine Bezeichnung tippen oder `#` und
  seine Nummer.
- Das Formular eines Datensatzes zeigt die Datensätze, die auf ihn
  verweisen, als kleines Raster, und „Datensatz in … anlegen …“ beginnt
  einen neuen mit ausgefüllter Verknüpfung.
- **An Ort und Stelle ändern** (seit 1.3): „✎“ an einer Zeile dieses
  Rasters und „Hier ändern“ an einem verknüpften Datensatz, den ein
  Formularlayout zeigt, machen daraus einen kleinen Editor seiner
  einfachen Felder (Texte, Zahlen, Daten, Auswahlen, Ja / Nein), der für
  sich mit der Revision dieses Datensatzes speichert — das Formular darum
  wird dabei nicht gespeichert. Nur für wen diesen Datensatz ändern darf.
- Die Einstellungen einer Verknüpfung sagen, was geschieht, wenn der
  verknüpfte Datensatz gelöscht wird: nicht, solange Datensätze auf ihn
  verweisen; die Verknüpfung leeren; oder die verweisenden Datensätze
  mitlöschen. Letzteres geschieht nur, wenn Sie diese alle selbst
  löschen dürften.
- Eine Tabelle, deren Datensätze so mit einem verknüpften Datensatz
  gelöscht werden, ist eine **Untertabelle** der anderen: Seit 1.3 führt
  die Seite der App sie eingerückt unter dieser Tabelle.

## Dokumente (ab 0.7)

**Dokumente** in der Navigation eines Arbeitsbereichs enthält Dateien,
die zu keinem Datensatz gehören, in Ordnern, und findet Dateien nach Namen
und nach dem Text in ihnen.

- **Ordner:** Bearbeiter und Administratoren legen Ordner an (auch in
  Ordnern, bis acht tief), benennen sie um und löschen sie, wenn sie leer
  sind. Ein Administrator kann einen Ordner unter „Einstellungen des
  Ordners“ auf einige Rollen beschränken; ein Ordner darin ist mit
  beschränkt. Wer einen Ordner sieht, kann seine Dateien öffnen und
  herunterladen.
- **Dateien hinzufügen:** In einem Ordner lädt „Dateien hinzufügen“ eine
  oder mehrere Dateien hoch und legt sie dort ab (Bearbeiter und
  Administratoren). Auf der Seite einer Datei verschiebt ein Bearbeiter sie
  in einen anderen Ordner oder nimmt sie aus den Dokumenten; eine Datei,
  die kein Ordner und kein Datensatz enthält, wird nachts gelöscht.
- **Suche:** findet Dateien nach Namen oder nach dem Text in ihnen
  (Textdateien und PDFs; der Text wird kurz nach dem Hochladen gelesen):
  die in Ordnern, die Sie sehen, und die von Datensätzen, die Sie lesen
  dürfen — Dateien von Datensätzen erscheinen nur in der Suche, mit „in
  Datensätzen“.
- **Die Seite einer Datei** zeigt die Datensätze, die sie enthalten,
  soweit Sie sie lesen dürfen, mit Links dorthin.
- **Links:** „Link erzeugen“ gibt die Datei jedem, der die Adresse hat,
  ohne Anmeldung, für 1 bis 90 Tage. Die Adresse wird einmal gezeigt; „Die
  Links beenden“ beendet Ihre (die eines Administrators: alle). Ein Link
  endet auch, wenn die Person, die ihn erzeugt hat, den Arbeitsbereich
  verlässt. Skripte erzeugen und beenden Links mit
  `nx.files.share(id, { days })` und `nx.files.unshare(id)`.

## Import und Export

**Export:** „CSV“, „XLSX“ oder „JSON“ über dem Raster gibt Ihnen die
Ansicht, wie sie gezeigt wird – Filter, Reihenfolge, Suche, Spalten.
Eine Ansicht mit mehr als 20 000 Datensätzen wird im Hintergrund
geschrieben und auf einer Seite angeboten, sobald sie fertig ist; die
Datei wird einen Tag aufbewahrt.

**Import:** „Importieren …“ nimmt eine CSV-Datei, eine Excel-Mappe (ihr
erstes Blatt) oder ein JSON-Array von Objekten. Die erste Zeile nennt
die Spalten.

1. Datei wählen.
2. Sagen, welche Spalte in welches Feld geht, was mit einer Zeile
   geschieht (neuer Datensatz; einen vorhandenen ändern; eines von
   beiden) und woran eine Zeile ihren Datensatz findet (die Nummer des
   Datensatzes oder ein eindeutiges Feld).
3. „Prüfen, was geschehen würde“ versucht es wirklich und nimmt es
   zurück: Sie sehen, wie viele Datensätze angelegt und geändert würden
   und welche Zeilen warum abgelehnt werden.
4. Importieren. Gibt es abgelehnte Zeilen, wird nichts importiert, außer
   Sie kreuzen an, dass die übrigen importiert werden sollen.

Die Automatisierungen der Tabelle laufen für jede importierte Zeile, wie
für einen im Formular angelegten Datensatz. Ein Administrator kann vor
der Prüfung „Ohne die Automatisierungen der Tabelle“ ankreuzen: Dann
laufen sie für diese Zeilen nicht, und das Prüfprotokoll vermerkt, wer
was so importiert hat.

Eine leere Zelle bedeutet leer. Dieselbe Datei zweimal zu importieren
ändert nichts. Eine Datei mit mehr als 20 000 Zeilen wird im Hintergrund
importiert: Geprüft werden ihre ersten 1 000 Zeilen; die Zeilen, die
sich schreiben lassen, werden geschrieben, die anderen mit ihrer
Zeilennummer aufgelistet.
Eine Datei darf höchstens 500 000 Zeilen und 200 Spalten haben und
insgesamt höchstens 10 Millionen gefüllte Zellen.

## Drucken

Eine Tabelle kann Drucklayouts haben: wie einer ihrer Datensätze als
PDF gedruckt wird – eine Bestellung, ein Lieferschein, ein Etikett.

- **Einen Datensatz drucken:** Das Formular des Datensatzes nennt unter
  „Dokumente“ die Layouts, mit denen Sie drucken dürfen. Ein Klick
  öffnet die PDF in einem neuen Tab. „Ablegen“ legt die PDF stattdessen
  in ein Dateifeld des Datensatzes, wo sie beim Datensatz bleibt (dazu
  brauchen Sie das Recht, den Datensatz zu ändern).
- **Jeden Datensatz einer Ansicht:** „Jeden angezeigten Datensatz
  drucken …“ über dem Raster macht eine PDF aus allen Datensätzen, die
  die Ansicht zeigt – mit ihrem Filter, ihrer Suche und Reihenfolge –,
  jeder Datensatz auf einer neuen Seite mit eigenen Seitenzahlen. Mit
  „mit den PDFs der Datensätze“ folgen jedem Datensatz die PDFs aus
  seinen Dateifeldern. Sie wird im Hintergrund erstellt; die Seite, die
  sich öffnet, bietet die Datei an, sobald sie fertig ist (bis zu 2 000
  Datensätze; die Datei wird einen Tag aufbewahrt).
- **Gedruckt wird, was Sie lesen dürfen:** Ein Feld, das Sie nicht
  lesen dürfen, fehlt, ebenso eine Liste, deren Bedingung eines nennt.
  Datumsangaben und Zahlen stehen so da, wie Ihre Sprache sie schreibt,
  ebenso die Texte des Layouts, wo sie eine Übersetzung haben.

**Ein Layout gestalten** (Administratoren): „Drucklayouts …“ auf der
Seite der Felder einer Tabelle. Eine Seite hat eine Kopf- und eine
Fußzeile, die auf jeder Seite gedruckt werden, und dazwischen den
Hauptteil. Jeder Teil enthält Blöcke, einer unter dem anderen:

- *Text* – `{name}` darin steht für den Wert des Feldes mit diesem
  internen Namen. Ein zweiter Text für die andere Sprache ist möglich.
- *Felder* – Felder mit ihren Namen, in einer bis vier Spalten.
- *Bild* – das erste Bild eines Dateifeldes.
- *Liste* (nur im Hauptteil) – die Datensätze einer Verknüpfungsliste
  als Tabelle, die über Seiten weiterläuft und ihren Kopf wiederholt,
  eine Spalte je Feld und darunter Summe, Durchschnitt, Anzahl, kleinster
  oder größter Wert. Bedingung und Reihenfolge lassen sich aus einer
  Ansicht der anderen Tabelle übernehmen.
- *Spalten* – Blöcke nebeneinander. *Abstand*, *Seitenumbruch*,
  *Seitenzahl* („Seite 1 von 3“).

**Blöcke frei platzieren** (ab 0.9): „Platzieren“ an einem Text,
Feldern, einem Bild oder der Seitenzahl nimmt ihn aus dem Fluss und
stellt ihn an eine Stelle seines Teils. Unter jedem Teil ist seine
Fläche maßstäblich mit einem Raster gezeichnet („Raster (mm)“ unter
„Seite“: 1, 2, 5 oder 10 mm); einen platzierten Block ziehen, um ihn zu
verschieben, und an seiner Ecke ziehen, um seine Größe zu ändern, oder
„Von links“, „Von oben“, Breite und Höhe in Millimetern eintippen. Ein
Block mit Höhe wird abgeschnitten, wo sein Text nicht hineinpasst; ohne
Höhe ist er so hoch wie nötig. Platzierte Blöcke der Kopf- und Fußzeile
stehen auf jeder Seite (der Teil braucht eine Höhe), die des Hauptteils
auf der ersten Seite, und die fließenden Blöcke beginnen unter dem
untersten von ihnen – der Platz für ein Adressfeld oder einen Kasten mit
Bestelldaten über einer Liste. „Zurück in den Fluss“ stellt einen Block
wieder ans Ende seines Teils. Listen, Spalten, Abstände und
Seitenumbrüche fließen immer.

„Vorschau“ zeigt einen Datensatz – den ersten oder den mit der
angegebenen Nummer – durch das Layout, wie es im Formular steht, ohne
es zu speichern. „Wer damit drucken darf“: alle, die die Tabelle lesen,
oder nur einige Rollen. Administratoren dürfen immer.

## Bauen (Administratoren eines Arbeitsbereichs)

- **Apps und Tabellen:** „Neue App“ auf der Seite des Arbeitsbereichs,
  „Neue Tabelle“ auf der Seite der App. Dort (seit 1.2) nummeriert
  „Reihenfolge der Tabellen“ sie und blendet manche für Mitglieder aus,
  die nicht bauen — Ausblenden ist keine Berechtigung: die Adresse geht
  weiter, wie die Regeln es erlauben. In den Einstellungen der App lässt
  „Mitgliedern, die nicht bauen, nur die Seiten dieser App zeigen“ für
  sie die Tabellen und die App-Navigation weg.
- **Was die Tabelle aufbewahrt** (seit 1.2, auf ihrer Felder-Seite):
  „Keinen Änderungsverlauf führen“ hält neue Einträge an (was da ist,
  bleibt, bis es abläuft, und daraus lässt sich nichts wiederherstellen);
  „Keine Dateifelder“ hält Dateifelder von der Tabelle fern — solange sie
  eines hat, lässt es sich nicht einschalten.
- **Felder:** „Felder“ unter dem Raster oder „+“ am Ende des
  Rasterkopfs. Ein Feld kann Pflichtfeld, eindeutig, indiziert und
  durchsuchbar sein und einen Vorgabewert haben. Den Typ eines Feldes
  mit Werten zu ändern geschieht im Hintergrund, Wert für Wert; was sich
  nicht umwandeln lässt, wird leer, und Sie erfahren vor dem Bestätigen,
  wie viele das sind.
- **Papierkorb:** Ein Feld oder eine Tabelle, die Sie entfernen, kommt
  zuerst mit ihren Werten in den Papierkorb und lässt sich wieder
  herausholen. Aus dem Papierkorb löschen ist endgültig. Bevor ein Feld
  geht, listet die Seite auf, was es verwendet.
- **Formular:** „Formular“ auf der Felder-Seite ordnet das Formular des
  Datensatzes: Reiter, Abschnitte mit einer bis vier Spalten,
  Überschriften.
- **Namen in der anderen Sprache:** Tabellen, Felder und Ansichten
  können einen zweiten Namen haben, den Personen mit dieser Sprache
  sehen.
- **„Strukturänderungen“** listet jede Änderung der Struktur mit der
  Person, die sie gemacht hat.
- **„Sicherungen“** (ab 0.9) listet die Sicherungen des Arbeitsbereichs,
  die die Instanz aufbewahrt – jede Nacht wird eine geschrieben, wenn wer
  sie betreibt ein Verzeichnis dafür eingestellt hat –, mit Zeit und
  Größe. „Jetzt sichern“ schreibt sofort eine; ein Klick auf die Zeit lädt
  sie herunter. „Als neuen Arbeitsbereich wiederherstellen“ macht daraus
  einen Arbeitsbereich der Organisation neben diesem (für Administratoren
  der Organisation). „An die Stelle dieses Arbeitsbereichs setzen“ ersetzt
  Apps, Tabellen, Datensätze, Historie, Ansichten und Dateien durch die der
  Sicherung – nur mit dem Kästchen angekreuzt, das das sagt; Mitglieder,
  API-Schlüssel und der Datenbankzugang bleiben. Sichern und Herunterladen
  stehen im Prüfprotokoll.

### Berechnete Felder, Zusammenfassungen, Hervorheben, Formularbedingungen (seit 0.4)

- **Berechnetes Feld:** Kreuzen Sie „Durch eine Formel berechnet“ an,
  wenn Sie ein Zahlen-, Text-, Ja/Nein-, Datums-, Uhrzeit- oder
  Datum-und-Uhrzeit-Feld anlegen. Die Formel wird Teil für Teil
  zusammengesetzt — ein Feld des Datensatzes, eine Zahl, ein Text, ein
  Datum, Summe, Differenz, Produkt oder Quotient, negativ, gerundet, Texte
  aneinander, der erste Teil mit Wert, „wenn … dann … sonst“ mit einer
  Prüfung. Es gibt keine Formelsprache zu tippen. Die Datenbank berechnet
  den Wert, wann immer sich ein Datensatz ändert, auch für die
  vorhandenen; niemand schreibt ihn. Ein Quotient wird nach zehn
  Nachkommastellen abgeschnitten; durch null oder ein leeres Feld geteilt
  gibt keinen Wert. Eine Formel besteht aus den eigenen Feldern des
  Datensatzes, nicht aus anderen berechneten Feldern oder anderen
  Tabellen. Die Felder, die sie verwendet, behalten Namen und Typ und
  können nicht in den Papierkorb, solange sie sie verwendet. „Nicht mehr
  berechnen“ macht das Feld zu einem gewöhnlichen, das seine Werte
  behält. Ein Feld wird von Anfang an berechnet oder nie.
- **Aus verknüpften Datensätzen zusammengefasst:** In den Einstellungen
  eines leeren Zahlen-, Text- oder Datumsfeldes wählen Sie eine Liste von
  Verknüpfungen der Tabelle und was aus ihren Datensätzen werden soll:
  ihre Anzahl, oder Summe, Durchschnitt, kleinster, größter oder erster
  Wert eines ihrer Felder, oder ihre Texte mit „; “ aneinandergereiht.
  Der Wert wird beim Lesen berechnet, aus den Datensätzen, die **Sie**
  sehen dürfen — wer weniger Zeilen sieht, sieht eine kleinere Summe.
  Niemand schreibt ihn; Ansichten können danach filtern, aber nicht
  ordnen oder gruppieren.
- **Hervorheben** (Einstellungen der Ansicht): bis zu fünf Regeln, je
  eine Prüfung eines Feldes und eine Farbe, für die ganze Zeile oder nur
  die Zelle dieses Feldes. Die erste zutreffende Regel zählt.
- **Formularbedingungen** (Formular-Designer): Ein Feld kann **nur
  gezeigt werden, wenn** eine Prüfung eines anderen Feldes zutrifft, und
  **nur geändert werden, wenn** eine andere zutrifft. Das Formular folgt
  beim Tippen; beim Speichern entscheidet der Server neu: Ein nicht
  gezeigtes Feld behält, was es hatte, eine Änderung an einem Feld, das
  jetzt nicht geändert werden darf, wird abgelehnt. Diese Bedingungen
  gehören zum Formular; eine Zelle des Rasters oder die REST-API halten
  sich an die Berechtigungen der Tabelle, nicht an sie.
- **Seit 1.2** kann ein ganzer **Abschnitt** nur gezeigt werden, wenn
  eine Prüfung zutrifft; seine Felder gelten dann als nicht gezeigt.
  Elemente und Abschnitte werden im Designer an ihrem Griff (⠿)
  **gezogen**; die Pfeile gehen weiter. Ein Formular kann den
  **verknüpften Datensatz zeigen** („der verknüpfte Datensatz,
  gezeigt“): einige seiner Felder, wie Sie sie lesen dürfen, und einen
  Link, der ihn öffnet. Neben dem Standard-Layout kann eine Tabelle
  **Layouts für Rollen** haben: „Neues Layout“ mit einem Namen, dann die
  Rollen, für die es ist. Ein Mitglied mit einer davon sieht dieses
  Layout (das erste nach Namen, wenn mehrere passen); ein Layout sagt,
  wo etwas steht, nicht, wer es lesen oder ändern darf.

### Seiten (seit 0.4)

Eine **Seite** stellt mehreres einer App nebeneinander: ein Dashboard mit
Zahlen, einem Diagramm und einer Liste, ein paar Knöpfe, eine Erklärung.
Seiten stehen auf der Startseite der App; Administratoren legen sie dort
an („Neue Seite“).

- **Bausteine:** ein **Text** (Absatz, Überschrift oder Hinweis), eine
  **Ansicht** — jede gespeicherte Ansicht, so gezeigt, wie sie ist: Zeilen
  (die ersten, mit einem Verweis auf die ganze Ansicht), eine Tafel, ein
  Kalender, eine Galerie, ein Diagramm oder eine Pivot-Tabelle —, eine
  **Kennzahl** (die Zahl der Datensätze oder Summe, Durchschnitt,
  kleinster oder größter Wert eines Zahlenfelds, einer ganzen Tabelle oder
  einer Ansicht), ein **Knopf**, der ein Knopfskript ausführt, eine
  **Eingabe** und drei, die andere Bausteine enthalten: ein **Behälter**,
  **Reiter** und eine **Aufklappliste**.
- **Bearbeiten:** „Seite bearbeiten“ zeigt die Arbeitsfläche. Fügen Sie
  Bausteine aus der Palette hinzu, ziehen Sie einen an seinem Griff (⠿) an
  eine andere Stelle — auch in einen Behälter, einen Reiter oder einen
  Abschnitt — und ziehen Sie seinen rechten Rand, um ihn breiter oder
  schmaler zu machen; eine Seite ist zwölf Spalten breit. Jede Änderung
  wird sofort gespeichert. „Einstellungen“ eines Bausteins öffnet seine
  Einstellungen an der Seite.
- **Eingaben und Filter:** Eine Eingabe setzt einen **Seitenparameter** —
  getippt oder gewählt unter den Optionen eines Auswahlfelds, Ja und Nein,
  den Mitgliedern oder den Datensätzen, zu denen ein Verknüpfungsfeld
  führen kann. Eine Ansicht oder Kennzahl kann nach Parametern gefiltert
  werden: „Datensätze, deren Kategorie der Parameter category ist“. Die
  Parameter stehen in der Adresse der Seite; ein gefiltertes Dashboard
  kann also als Lesezeichen gespeichert oder verschickt werden.
- **Was jede Person sieht:** Jede Ansicht und Kennzahl liest als die
  Person, die die Seite ansieht, mit den Regeln ihrer Tabelle und den
  Feldern, die sie lesen darf — eine Seite zeigt niemandem mehr als die
  Ansichten. Eine Seite kann **verborgen** sein (nicht aufgeführt, über
  ihre Adresse zu öffnen) und auf Rollen beschränkt werden.
- **Live:** Ändern sich Datensätze einer Tabelle, werden die Bausteine,
  die sie zeigen, neu gelesen.
- **Noch nicht:** Seiten werden nicht in die andere Sprache übersetzt, und
  die Reihenfolge der Seiten ist die, in der sie angelegt wurden.

### Skripte (seit 0.4)

Administratoren schreiben **Skripte** in JavaScript für eine App:
**Skripte** auf der Seite der App. Ein Skript läuft im Browser derer, die
die App benutzen, mit deren Rechten — es kann nichts, was sie nicht auch
über die Seiten könnten. Jede Funktion von `nx` mit Beispielen steht in
der [Skript-Referenz](scripting.md) (Englisch).

- **Arten:** Ein **Schaltflächen**-Skript läuft, wenn eine Schaltfläche
  gedrückt wird, die es nennt; das Skript **Beim Öffnen** läuft, wann
  immer eine Seite der App geöffnet wird; **globale Funktionen** sind ein
  Modul, das die anderen Skripte mit `import { … } from './globals.js';`
  importieren. Eine App hat von den letzten beiden je eines und beliebig
  viele Schaltflächen-Skripte.
- **Auf dem Server** (ab 0.5, wo der Betreiber Server-Skripte
  eingeschaltet hat): ein Skript, das auf dem Server läuft, nicht im
  Browser — als Aktion „Ein Skript auf dem Server ausführen“ einer
  Automatisierung (es bekommt das Ereignis, die Tabelle und den
  Datensatz; was es wirft, lehnt die Änderung ab), nach Zeitplan oder für
  die Aufrufe eines eingehenden Webhooks (es bekommt den Inhalt). Sein
  `nx` arbeitet in derselben Transaktion: `nx.table(…).where(…).all()`,
  `nx.record(…)`, `.create(…)`, `record.update(…)`, `record.delete()`,
  `nx.mail.send({ to, subject, text })`; kein `nx.ui`, kein `nx.http`. Es
  importiert die globalen Funktionen wie die anderen und wird angehalten,
  wenn es zu lange läuft oder zu viel verbraucht.
- **Der Editor** prüft beim Tippen: Eine Tabelle oder ein Feld, das die
  App nicht hat, ein Wert der falschen Art, eine vertippte Funktion
  werden unterstrichen, mit dem Grund, wenn Sie darauf zeigen; die
  Vervollständigung bietet die Tabellen und Felder der App an
  (Strg+Leertaste). Die Prüfung kennt die Tabellen und Felder, die **Sie**
  benutzen dürfen.
- **Entwurf und veröffentlichte Version:** „Speichern“ behält den
  Entwurf, den nur Administratoren sehen; „Speichern und veröffentlichen“
  macht ihn zur nächsten Version, und die neueste Version ist, was läuft.
  „Veröffentlichte Versionen“ listet sie alle; eine ältere kann wieder
  zum Entwurf gemacht werden.
- **Schaltflächen:** Im Formular-Designer fügen Sie „Schaltfläche: …“ in
  einen Abschnitt ein, mit einer Beschriftung; in den Einstellungen einer
  Ansicht setzt „Schaltflächen in den Zeilen“ bis zu drei Schaltflächen
  an den Anfang jeder Zeile. Eine Schaltfläche führt ihr Skript mit der
  Tabelle, dem Datensatz und der Ansicht aus; solange das Skript nicht
  veröffentlicht ist, tut sie nichts.
- **`nx`, was ein Skript benutzen kann:** `nx.table('items').where({
  status: 1 }).orderBy('-stock').limit(20).all()`, `first()`, `get(id)`,
  `create({ … })`; ein Datensatz hat `fields`, `update({ … })`,
  `delete()`, `reload()`. Werte sind so, wie die REST-API sie hat (eine
  exakte Zahl ist Text wie "12.50", eine Auswahl die Nummer ihrer
  Option). Weiter: `nx.ui.alert / confirm / toast / openRecord /
  openTable / refresh`, `nx.files.url(id)`, `nx.export.csv / xlsx /
  json(tabelle, ansicht)`, `nx.print.record(tabelle, id, layout)`,
  `nx.user` (id, Name, E-Mail, Rollen, `hasRole`) und `nx.log`. Eine
  abgelehnte Änderung wirft einen Fehler mit der Meldung des Servers, den
  die Schaltfläche zeigt.
- **Was Skripte nicht können:** Sie laufen nur im Browser, also nicht bei
  Änderungen über das Raster, einen Import oder die REST-API, und alles,
  was sie prüfen, kann umgehen, wer die App benutzt — Daten schützen die
  Regeln der Tabelle.
- **Andere Server:** `nx.http(adresse, { method, headers, body })` lässt
  den Server eine Anfrage stellen und antwortet mit `status`, `ok`,
  `headers`, `body` und `json()` — aber nur an Adressen, die der Betreiber
  erlaubt; ist keine erlaubt (die Voreinstellung), lehnt er jede ab.
  Weiterleitungen werden nicht verfolgt, Cookies weder gesendet noch
  behalten, und Anfrage wie Antwort dürfen bis zu 2 MB haben, in 15
  Sekunden. Was ein Skript sendet, kann jeder sehen und selbst senden, der
  die App benutzt: Ein Schlüssel für einen anderen Server im Skript ist
  kein Geheimnis.

### Eigene Komponenten (ab 0.7)

Eine **eigene Komponente** ist ein Skript der Art „Eigene Komponente“:
ein JavaScript-Modul mit einer **HTML-Vorlage**, **CSS** und den
**Eigenschaften**, die es nimmt (Namen, einer je Zeile). Administratoren
schreiben sie unter **Skripte** wie die anderen, mit Entwurf und
veröffentlichten Versionen; eine Version ist die ganze Komponente.

- **Wo sie erscheint:** auf einer Seite als Baustein „Eigene Komponente“
  der Palette, dessen Einstellungen sie wählen und jeder Eigenschaft einen
  Wert (Text) geben; in einem Formularlayout als „Komponente: …“ über
  einen ganzen Abschnitt, mit dem Datensatz des Formulars. Solange sie
  nicht veröffentlicht oder wenn sie gelöscht ist, sagt ihr Platz das.
- **Was sie bekommt:** ihr Standardexport wird einmal mit `ctx`
  aufgerufen: `ctx.root` enthält die Vorlage (ihr CSS gilt nur dort),
  `ctx.props` die Werte, `ctx.params` die Parameter der Seite,
  `ctx.table` und `ctx.record` den Datensatz eines Formulars (so, wie ihn
  lesen darf, wer sie ansieht; nichts auf einer Seite oder bei einem neuen
  Datensatz) und `ctx.nx`.
- **In der Seite (der Normalfall):** Sie läuft in einer eigenen Shadow
  Root mit ganz `nx`, als wer sie ansieht — wie ein Schaltflächen-Skript
  kann sie nichts, was diese Person nicht auch über die Seiten könnte.
  Für Code, den die Administratoren geschrieben oder gelesen haben.
- **Abgeschottet:** Für Code von anderswo „Abgeschottet“ ankreuzen. Dann
  läuft sie in einem eigenen Rahmen, der weder die Seite noch die Sitzung,
  Cookies oder das Netz erreicht. Ihr `nx` liest nur Datensätze
  (`nx.table(…)…all()`, `first()`, `get(id)`, `nx.record(…)`, als wer sie
  ansieht), zeigt eine Meldung (`nx.ui.toast`) und öffnet einen
  Datensatz (`nx.ui.openRecord`); der Rahmen wächst auf die Höhe dessen,
  was sie zeigt. Was sie gelesen hat, kann sie trotzdem zeigen oder beim
  Verlassen ihres Rahmens mitnehmen — geben Sie ihr keine Daten, die ihre
  Betrachter nicht ohnehin sehen dürften.
- **Wenn sie fehlschlägt:** steht der Fehler an ihrem Platz; der Rest der
  Seite läuft weiter.

### Automatisierungen (ab 0.5)

Eine **Automatisierung** einer Tabelle tut etwas, wann immer ein
Datensatz der Tabelle angelegt, geändert oder gelöscht wird:
**Automatisierungen** auf der Seite der Felder der Tabelle. Sie läuft auf
dem Server, im selben Schritt wie die Änderung — gleich, ob die Änderung
in einem Formular, im Raster, durch einen Import oder über die REST-API
gemacht wird —, und schlägt eine ihrer Aktionen fehl oder lehnt ab, wird
die Änderung nicht gemacht. Die Meldung einer Ablehnung erscheint in
der Sprache dessen, der die Änderung macht.

- **Wann:** wenn ein Datensatz angelegt, geändert oder gelöscht wird,
  beliebig kombiniert; bei einer Änderung auf Wunsch nur, wenn sich eines
  der angekreuzten Felder ändert.
- **Bedingung:** Prüfungen von Feldern des Datensatzes gegen Werte — „ist“,
  „ist kleiner als“, „ist leer“ usw. —, von denen alle oder eine gelten
  müssen. Ohne Bedingung läuft sie jedes Mal.
- **Aktionen,** nacheinander: Felder des Datensatzes setzen; einen
  Datensatz einer Tabelle anlegen, auf Wunsch mit diesem verknüpft;
  Felder der Datensätze setzen, zu denen eine Verknüpfung führt; den
  Datensatz oder die verknüpften Datensätze löschen; die Änderung mit
  einer Meldung in beiden Sprachen ablehnen; **eine Mail senden**; **den
  Datensatz mit einem Drucklayout in ein Dateifeld drucken**. Ein Feld
  „wird“ zu einem Wert, oder eine Zahl „wächst um“ bzw. „sinkt um“ einen
  Wert.
- **Mails** gehen an die Adresse in einem E-Mail-Feld, an das Mitglied in
  einem Benutzerfeld, an die Mitglieder mit einer Rolle oder an
  eingetippte Adressen — jede Adresse einmal. Betreff und Text werden in
  beiden Sprachen geschrieben; `{feld}` steht für den Wert eines Feldes
  (`{name}`, `{stock}`). Ein Mitglied bekommt die Mail in seiner Sprache,
  alle anderen in der des Arbeitsbereichs. Eine Mail kann das PDF des
  Datensatzes mit einem Drucklayout mitnehmen. Mails gehen erst hinaus,
  wenn die Änderung gespeichert ist; eine abgelehnte Änderung sendet
  keine.
- **Werte** werden durch Zeigen zusammengesetzt, wie die Formel eines
  berechneten Feldes: Felder des Datensatzes, Zahlen, Texte, Daten,
  Summen, „erster mit Wert“, „wenn … dann … sonst“, und jedes Feld noch
  einmal so, wie es **vor der Änderung** war — „Bestand wächst um Menge −
  Menge (vor der Änderung)“ hält einen Bestand auch dann richtig, wenn
  eine Bewegung geändert wird.
- **Handelt als** wer die Änderung macht, mit dessen Rechten (was diese
  Person nicht darf, darf auch die Automatisierung nicht), oder als die
  Automatisierung des Arbeitsbereichs, mit der Rolle, die ein
  Administrator ihr gibt; der Verlauf eines Datensatzes nennt dann
  „Automation“.
- **Grenzen:** Automatisierungen dürfen einander auslösen — eine
  Änderung, die eine macht, lässt die Automatisierungen dieses Datensatzes
  laufen — höchstens 3 tief, und eine Änderung löst höchstens 200
  Änderungen aus; darüber hinaus wird nichts gespeichert, und die Meldung
  nennt die Automatisierungen der Kette. Eine Automatisierung läuft nie
  ein zweites Mal für den Datensatz, für den sie gerade läuft.
- **Versionen:** jedes Speichern ist eine Version, unter dem Editor
  aufgeführt mit wer und wann. Eine Automatisierung lässt sich
  ausschalten, ohne sie zu löschen, und die Automatisierungen einer
  Tabelle laufen in der Reihenfolge der Liste („↑“ zieht eine vor).
- Ein Feld oder eine Tabelle, die eine Automatisierung nennt, lässt sich
  weder umbenennen noch entfernen, solange sie das tut: zuerst die
  Automatisierung ändern.
- **Webhooks:** „Einen Webhook aufrufen“ schickt den Datensatz, wie ihn
  die Person liest, die die Änderung macht, an eine Adresse eines anderen
  Systems, sobald die Änderung gespeichert ist. Webhooks werden in den
  Einstellungen des Arbeitsbereichs angelegt („Webhooks“): ein Name und
  eine Adresse; das Geheimnis, mit dem die Aufrufe signiert werden, wird
  einmal angezeigt. Jeder Webhook listet seine letzten Aufrufe — wartend,
  zugestellt oder fehlgeschlagen, mit der Antwort der Gegenseite —, und
  ein Aufruf lässt sich erneut senden. Die Installation ruft nur Adressen
  auf, die ihr Betreiber erlaubt.
- **Eingehende Webhooks** (Felderseite der Tabelle, „Eingehende Webhooks
  dieser Tabelle“): eine Adresse, die ein anderes System mit JSON aufruft —
  jeder Aufruf legt einen Datensatz an oder ändert den, dessen
  Schlüsselfeld den mitgebrachten Wert hat. Für jedes Feld geben Sie an, wo
  im JSON es steht (`/item/name`). Das Geheimnis wird einmal angezeigt; das
  aufrufende System sendet es mit jedem Aufruf. Ein Aufruf handelt als die
  Automatisierung des Arbeitsbereichs (sie braucht eine Rolle); die Seite
  listet die letzten Aufrufe und warum einer abgelehnt wurde.
- **Nach Zeitplan** statt bei Änderungen: Zeiten als Cron-Ausdruck
  (Minute Stunde Tag Monat Wochentag, „0 6 * * 1-5“ ist sechs Uhr an
  jedem Werktag) in einer Zeitzone. Zu jeder Zeit läuft sie für jeden
  Datensatz, für den ihre Bedingung gilt — „jeden Morgen den Bestand
  jedes knappen Artikels auf seine Bestellmenge setzen“ — als die
  Automatisierung des Arbeitsbereichs (sie braucht deren Rolle, siehe
  unten), höchstens 200 Datensätze und Änderungen je Lauf.
- **Läufe:** Der Editor einer Automatisierung listet ihre letzten Läufe
  auf — wann, wer die Änderung gemacht hat, der Datensatz, ob sie erledigt,
  abgelehnt oder fehlgeschlagen ist (mit der Meldung) und wie lange sie
  gedauert hat. Läufe werden 30 Tage aufbewahrt, abgelehnte und
  fehlgeschlagene 90.
- **Die Rolle von „Automation“** wird auf der Seite **Mitglieder** des
  Arbeitsbereichs unter „Automatisierungen“ vergeben: eine Grundrolle und
  Rollen der Organisation, wie bei einem Mitglied. Solange sie keine hat,
  lehnen Automatisierungen, die als Automatisierung laufen, die Änderung
  ab.

### Verbindungen zu anderen Systemen

Eine **Verbindung** erreicht einen Webdienst eines anderen Systems mit
dessen Zugangsdaten (Einstellungen des Arbeitsbereichs, „Verbindungen“;
Administratoren).

- **Angelegt** mit einem Namen und einer Basisadresse
  (`https://api.example.org/v2`). Ihre Seite legt dann die **Anmeldung**
  fest — keine, ein Schlüssel in einem Header (`X-API-Key`), ein
  Bearer-Token, Benutzer und Passwort oder OAuth 2 mit Client Credentials
  (eine Token-Adresse, eine Client-ID und, falls der Dienst einen
  verlangt, ein Scope; die Zugangsdaten sind dann das Secret des Clients,
  ein Token wird damit geholt und bis kurz vor seinem Ablauf verwendet) —,
  eine **Zeitgrenze** für eine Anfrage (1 bis 60 Sekunden, leer: 15) und
  ihre **Aktionen**: ein
  Name, eine Methode und ein Pfad unter der Basisadresse. Ein Name in
  geschweiften Klammern im Pfad (`/customers/{id}`) übernimmt den Wert
  dieses Namens aus der Eingabe; der Rest der Eingabe geht bei GET und
  DELETE als Query, bei POST, PUT und PATCH als JSON-Body mit.
- **Aktionen, die eine Liste lesen** (Methode GET; „Antwort“ unter der
  Aktion), geben an, wo die Datensätze in der Antwort stehen — ein Pfad
  aus Namen und Zahlen mit Punkten, etwa `data.items`, oder leer, wenn die
  Antwort selbst die Liste ist — und wie die Liste weitergeht: nur eine
  Seite, nummerierte Seiten (der Parameter der Seite und, falls gewünscht,
  der Seitengröße), Offset und Limit, ein Cursor, den die Antwort für die
  nächste Seite gibt (und wo er steht, etwa `meta.next`), oder die nächste
  Seite im `Link`-Header der Antwort (sie muss unter der Basisadresse
  bleiben). Probiert man eine solche Aktion auf der Seite der Verbindung
  aus, zeigt sie eine Seite Datensätze und eine Schaltfläche für die
  nächste. Synchronisierte Tabellen werden diese Aktionen lesen.
- **Zugangsdaten** (Schlüssel, Token oder Passwort) werden auf der Seite
  eingegeben und danach nie wieder angezeigt: Sie werden mit dem Schlüssel
  der Installation versiegelt aufbewahrt, und niemand liest sie aus der
  Datenbank. Neue ersetzen sie; sie lassen sich entfernen.
- **Eine Aktion aufrufen:** aus einer Automatisierung („Eine Verbindung
  aufrufen“, mit dem Datensatz als Eingabe, sobald die Änderung
  gespeichert ist), aus den Skripten von Seiten —
  `await nx.connection("stock").invoke("item", { id: 7 })` antwortet
  `{ status, ok, body }`, der Body als JSON gelesen, wo er JSON ist — und
  von der Seite der Verbindung („Eine Aktion ausprobieren“, mit einer als
  JSON eingegebenen Eingabe). Skripte dürfen eine Verbindung nur aufrufen,
  wenn ihre Einstellung „Wer sie aus Seitenskripten aufrufen darf“ den
  Besucher zulässt (Administratoren immer; beim Anlegen nur
  Administratoren); die Zugangsdaten erreichen den Browser nie.
- **Das Protokoll:** Die Seite zeigt, ob die Verbindung funktioniert, ihre
  letzten Aufrufe — woher, welcher Datensatz, welchen Status die
  Gegenseite antwortete, wie lange es dauerte, die Anfrage (Methode und
  Adresse; nie die Zugangsdaten) und den Anfang der Antwort — und behält
  die neuesten 1 000. Ein Aufruf aus einer Automatisierung wird nur dann wiederholt,
  wenn die Gegenseite gar nicht antwortet.
- Eine Verbindung oder Aktion, die eine Automatisierung aufruft, lässt
  sich nicht entfernen.
- Die Installation ruft nur Adressen auf, die ihr Betreiber erlaubt, und
  standardmäßig keine in einem privaten Netz. Eine
  Sicherung des Arbeitsbereichs enthält seine Verbindungen ohne
  Zugangsdaten: Nach einer Wiederherstellung werden sie neu gesetzt.

### Synchronisierte Tabellen

Eine Tabelle kann ihre Datensätze aus einem anderen System übernehmen,
ihre eigenen Änderungen dorthin schicken, oder beides (Seite der Tabelle
im Baumodus, „Mit einem anderen System synchronisieren“;
Administratoren). Sie liest eine **Liste** — eine Aktion einer
Verbindung, die eine Liste liest (siehe oben) — Seite für Seite.

- **Einstellungen:** die Liste, eine Eingabe für ihre Aktion, falls sie
  eine braucht (ein JSON-Objekt wie `{"status": "active"}`), das
  **Schlüsselfeld** — ein eindeutiges Text- oder Zahlenfeld — und wo der
  Schlüssel in einem entfernten Datensatz steht, und für jedes Feld, wo
  sein Wert steht: ein JSON Pointer wie `/name` oder `/price/amount`
  (leer: Die Synchronisierung lässt das Feld in Ruhe). Optional ein
  Parameter, der den Beginn des letzten gelungenen Laufs bekommt, für
  einen Dienst, der nur das seitdem Geänderte geben kann, und ein
  **Zeitplan** (ein Cron-Ausdruck in einer Zeitzone; ohne ihn läuft sie
  nur auf Anforderung).
- **Ein Lauf** findet zu jedem entfernten Datensatz über den Schlüssel
  seinen Datensatz und ändert ihn, oder legt einen neuen an — wie ein
  Import, mit denselben Prüfungen und Automationen; Datensätze, die nicht
  in der Liste stehen, bleiben. „Jetzt synchronisieren“ startet einen; es
  läuft immer nur einer. Ein Lauf, der stehen bleibt (ein Neustart, die
  Gegenseite antwortet nicht), macht mit der Seite weiter, an der er
  stand.
- **Richtung:** *aus dem anderen System lesen* (wie oben), *an das
  andere System schicken* oder *in beide Richtungen*. Eine
  Synchronisierung, die schickt, braucht zwei Aktionen der Verbindung,
  die einen Inhalt schicken (POST, PUT oder PATCH): eine, die einen
  entfernten Datensatz anlegt und mit ihm antwortet — die
  Synchronisierung nimmt den Schlüssel aus der Antwort, an der Stelle des
  Schlüssels —, und eine, die den entfernten Datensatz eines Schlüssels
  ändert; ein Platzhalter in ihrem Pfad wie `/items/{sku}` nimmt den
  Wert, den die Synchronisierung an der gleichnamigen Stelle (`/sku`)
  schickt. Geschickt wird ein entfernter Datensatz aus den Feldern an
  ihren Stellen: Zahlen als Zahlen, Wahrheitswerte als solche, ein leeres
  Feld als `null`, alles andere als der Text, den ein Export schreibt.
- **Schicken:** nach dem Lesen (in beide Richtungen) oder allein geht ein
  Lauf durch die Tabelle und schickt jeden Datensatz, der hier geändert
  wurde, seit beide Seiten zuletzt übereinstimmten — ein Datensatz ohne
  Schlüssel wird im anderen System angelegt, das ihm seinen Schlüssel
  gibt; die anderen werden dort geändert. Ein Datensatz, den das andere
  System ablehnt, steht mit dem Grund im Protokoll des Laufs und wird
  beim nächsten Lauf wieder versucht.
- **Wenn beide Seiten einen Datensatz geändert haben,** seit sie zuletzt
  übereinstimmten, entscheidet die Synchronisierung, wie Sie gewählt
  haben: *gewinnt das andere System* (seine Werte werden übernommen),
  *gewinnt diese Tabelle* (die Werte der Tabelle werden geschickt) oder
  *gewinnt die neuere Änderung* — dann geben Sie an, wo ein entfernter
  Datensatz sagt, wann er geändert wurde (ein JSON Pointer auf eine Zeit
  nach RFC 3339, etwa `/updated_at`); ohne eine solche Zeit gewinnt die
  Tabelle. Jeder Konflikt wird im Protokoll des Laufs gezählt.
- **Wenn ein Datensatz auf einer Seite fehlt** (seit 1.2): *auf der
  anderen behalten* (Voreinstellung), *hier löschen, wenn das andere
  System ihn nicht mehr aufführt*, oder *auf beiden Seiten löschen* (in
  beide Richtungen; dann wählen Sie die Aktion, die einen entfernten
  Datensatz löscht — ihr Pfad darf nur den Schlüssel nennen, etwa
  `DELETE /items/{sku}`). Gelöscht werden hier nur Datensätze, die die
  Synchronisierung gebracht oder zugeordnet hat, nur nach einem Lauf, der die
  ganze Liste gelesen hat (nicht nur das seit dem letzten Geänderte), und
  nie, wenn die Liste leer kam. Ein Datensatz, der nicht gelöscht werden
  kann, steht im Protokoll des Laufs; es zählt, was auf beiden Seiten
  gelöscht wurde.
- **Die Felder, die die Synchronisierung füllt,** kann nur sie ändern,
  solange sie nur liest: im Raster, im Formular und über die API sind sie
  schreibgeschützt. Eine Synchronisierung, die schickt, lässt sie allen
  außer dem Schlüssel, den nur sie schreibt. Die übrigen Felder der
  Tabelle bleiben für alle beschreibbar; ein Feld, das die
  Synchronisierung füllt, lässt sich nicht umbenennen, im Typ ändern oder
  löschen, solange sie es nennt.
- **Das Protokoll:** jeder Lauf mit seinem Auslöser, den gelesenen Seiten
  und Datensätzen, wie viele neu, geändert, unverändert oder nicht
  übernommen waren, wie viele er geschickt hat und auf wie viele
  Konflikte er stieß — mit Schlüssel und Grund der ersten 50 nicht
  übernommenen. Jede Seite und jeder geschickte Datensatz steht auch im
  Protokoll der Verbindung.
- Wird die Synchronisierung beendet, bleiben die Datensätze; ihre Felder
  lassen sich dann wieder ändern. Eine Verbindung, über die eine
  synchronisierte Tabelle liest, lässt sich nicht löschen. Eine Sicherung
  enthält die Synchronisierung; wiederhergestellt ist sie aus, bis man sie
  einschaltet (zuvor müssen die Zugangsdaten ihrer Verbindung neu gesetzt
  werden), und sie kennt noch keinen der Datensätze: Beim ersten Lauf in
  beide Richtungen gilt ein Datensatz, den es auf beiden Seiten gibt, als
  auf beiden geändert, und die Wahl, wer gewinnt, entscheidet.
- Löschen wird in keiner Richtung übertragen: Ein hier gelöschter
  Datensatz wird vom nächsten Lauf, der ihn liest, wieder angelegt, und
  einer, den es im anderen System nicht mehr gibt, bleibt hier.

### App-Pakete und Vorlagen (ab 0.8)

Eine App kann als **Paket** von einem Arbeitsbereich in einen anderen
gehen — dieser Instanz oder einer anderen: eine `.zip`-Datei mit ihren
Tabellen und Feldern, Ansichten, Formularen, Drucklayouts,
Berechtigungsregeln, Automatisierungen, Skripten und Seiten.

- **Export:** auf der Seite der App **Als Paket exportieren**. Mit
  „mit Datensätzen und Dateien“ enthält das Paket alle Datensätze der
  Tabellen der App und deren Dateien — an den Berechtigungsregeln vorbei,
  so wie ein Administrator sie liest; der Export steht im Prüfprotokoll.
  Ohne das nur die Definitionen.
- **Was es weglässt:** die Personen. Ein Paket nennt niemanden — keine
  Adressen, keine Namen, keine Mitglieder; was es jemandem zuschreibt,
  wird dem zugeschrieben, der es importiert. Außerdem fehlen der Verlauf
  der Datensätze, Kommentare, der Dokumentenbereich, was im Papierkorb
  liegt, und Verknüpfungen zu Tabellen anderer Apps (das
  Verknüpfungsfeld ist nicht im Paket).
- **Import:** auf der Seite des Arbeitsbereichs **App importieren**: das
  Paket wählen, der neuen App wenn gewünscht einen Namen geben,
  **Importieren**. Sie wird eine neue App neben den anderen, mit neuen
  Nummern im Inneren, und alles wird Ihnen zugeschrieben. Alles oder
  nichts: Ein Paket, das sich nicht importieren lässt, lässt den
  Arbeitsbereich, wie er war.
- **Über eine vorhandene App:** unter *Wohin* „über die App …“ wählen.
  Ein neueres Paket derselben App wird dann zuerst mit ihr verglichen:
  Eine Seite zeigt, was es hinzufügt (Tabellen, Felder, Ansichten, …), was
  es ändert und was nur hier ist. **Über die App importieren** schreibt
  es: Neue Tabellen und Felder werden angelegt, und Ansichten,
  Formularlayouts, Drucklayouts, Regeln, Automatisierungen, Skripte und
  Seiten gleichen Namens werden die des Pakets (eine Automatisierung und
  ein Skript als ihre nächste Version, ihr Verlauf bleibt). Nichts wird
  entfernt, der Typ eines Felds wird nie geändert, und es werden keine
  Datensätze importiert — die App behält ihre eigenen.
- **Namen:** Skripte und Definitionen nennen Tabellen beim internen
  Namen. Ein Paket wird deshalb nicht in einen Arbeitsbereich importiert,
  der schon eine Tabelle eines dieser Namen hat; die Meldung nennt sie.
  Die App selbst bekommt `_2`, `_3`, …, wenn ihr interner Name vergeben
  ist.
- Eine eigene Rolle, die die Organisation hier nicht hat, fehlt in Regeln
  und Feldberechtigungen.

**Vorlagen.** **Vorlagen** auf der Seite des Arbeitsbereichs (für seine
Administratoren) ist die Galerie: die **Startvorlagen**, die mit
No50kyear kommen — *Lager* und *Aufgaben* — und die **Vorlagen der
Organisation**. **Installieren** macht die Vorlage hier zu einer neuen
App, wie ein importiertes Paket, mit ihren Beispieldatensätzen, wenn „mit
ihren Beispieldatensätzen“ angehakt bleibt. Auf der Seite einer App
speichert **Als Vorlage veröffentlichen** ihr Paket — mit ihren
Datensätzen, wenn das angehakt ist — als Vorlage der Organisation, für die
Administratoren all ihrer Arbeitsbereiche. Wer eine Vorlage veröffentlicht
hat, und die Administratoren der Organisation entfernen sie; Apps, die aus
ihr installiert wurden, bleiben.

Betreiber können dasselbe auf der Kommandozeile (`no50kyear bundle
export` / `import`, siehe Betriebshandbuch); `no50kyear restore …
--adopt` macht aus einem Paket einen eigenen Arbeitsbereich.

### Das Datenmodell (ab 0.8)

**Datenmodell** auf der Seite einer App (für Administratoren des
Arbeitsbereichs) zeichnet die Tabellen der App mit ihren Feldern und den
Verknüpfungen zwischen ihnen: eine Linie vom Verknüpfungsfeld zur
Tabelle, auf die es verweist, gestrichelt bei viele zu viele. Tabellen
anderer Apps, die eine Verknüpfung erreicht, stehen grau am Rand.

- **Verschieben:** eine Tabelle ziehen; sie bleibt, wo sie hingestellt
  wird, für alle Administratoren. Noch nicht verschobene Tabellen stehen
  in Reihen darunter.
- **Verknüpfen:** vom Punkt oben rechts an einer Tabelle auf eine andere
  ziehen: das Formular **Neue Verknüpfung** darunter wird mit den beiden
  gefüllt; der Verknüpfung einen Namen geben (und den ihrer Gegenseite),
  „Jeder Datensatz verweist auf einen“ oder „Viele zu viele“ wählen,
  **Anlegen**.
- **Neue Tabelle** und **Neues Feld** unter dem Bild legen sie an wie auf
  den Seiten der Tabelle; ein neues Auswahlfeld führt weiter zu seinen
  Optionen. Ein Klick auf den Namen einer Tabelle öffnet ihre Felder, wo
  alles Weitere eingestellt wird.
- Wo die Tabellen stehen, geht in Sicherungen und Pakete mit.

## Wer was darf

Mitglieder haben im Arbeitsbereich eine Rolle: **Administrator**,
**Bearbeiter**, **Betrachter** oder kein Zugriff. Eine Organisation kann
eigene Rollen festlegen und Mitgliedern je Arbeitsbereich geben.

**Erscheinungsbild** (ab 0.9, auf der Seite einer Organisation, für ihre
Administratoren): die Farbe der oberen Leiste, die Farbe der Seitenspalte
mit den Apps und ein Logo (PNG, JPEG oder WebP, bis 200 KB) neben dem
Namen des Arbeitsbereichs auf den Seiten all ihrer Arbeitsbereiche. Die
Schrift auf beiden ist schwarz oder weiß, je nachdem, was besser lesbar
ist; der Inhalt der Seiten behält seine Farben.

- **Mitglieder** (Einstellungen des Arbeitsbereichs): jemanden mit
  E-Mail-Adresse und Rolle einladen. Hat die Installation keinen
  Mailserver, zeigt die Seite den Link zum Weitergeben.
- **„Gruppen des Single Sign-on“** (auf derselben Seite, wenn die
  Installation Gruppen ihres Anmeldedienstes liest): eine Gruppe des
  Dienstes und die Rolle und eigenen Rollen, die sie im Arbeitsbereich
  gibt. Wer in der Gruppe ist, wird bei der Anmeldung über den Dienst
  Mitglied; bei mehreren Gruppen zählt die stärkste Rolle und alle
  eigenen Rollen. Wer in keiner der Gruppen mehr ist, verliert eine
  solche Mitgliedschaft bei der nächsten Anmeldung. Diese Mitglieder sind
  mit „Durch Gruppe“ markiert; eine von Hand gespeicherte Änderung macht
  daraus eine eigene Mitgliedschaft, die die Gruppen nicht mehr ändern.
- **„Mail“** (Einstellungen des Arbeitsbereichs): der Absendername der
  Mails des Arbeitsbereichs und die Adresse, an die Antworten gehen. Die
  Adresse, von der sie kommen, ist die der Installation.
- **„Berechtigungen“** einer Tabelle: welche Rollen lesen, anlegen,
  bearbeiten und löschen dürfen, jeweils mit einer möglichen Bedingung
  an den Datensatz („nur wo Besitzer der aktuelle Benutzer ist“). Eine
  neue Tabelle lässt jedes Mitglied lesen und Bearbeiter ändern.
- **Felder** lassen sich für Lesen und Schreiben auf Rollen beschränken.
- **Apps** lassen sich auf Rollen beschränken.

Administratoren dürfen immer alles. Was die Regeln verwehren, ist
überall verwehrt: auf den Seiten, in Exporten, bei Dateilinks und in der
API.

## Eine Ansicht per Link teilen (seit 0.4)

Administratoren eines Arbeitsbereichs können Menschen außerhalb die
Datensätze einer Ansicht zeigen, ohne Konto: **„Öffentliche Links dieser
Ansicht“** am Ende der Einstellungen der Ansicht.

- **Was ein Link zeigt:** die Datensätze der Ansicht in ihrer Reihenfolge,
  mit ihren Spalten – so, wie die Ansicht ist, wenn der Link angelegt wird.
  Spalten, Reihenfolge und Filter werden übernommen; eine spätere Änderung
  der Ansicht ändert den Link nicht. Ein Link ist eine einfache Tabelle,
  Seite für Seite; man kann darin nichts ändern, suchen oder filtern.
- **Welche Felder:** die der Ansicht, deren Wert im Datensatz selbst steht
  und die keine Rollenliste jemandem vorenthält. Verknüpfungen zu anderen
  Datensätzen, Benutzer, Auswahlen aus einer anderen Tabelle, Rollups und
  Felder mit einer Rollenliste zum Lesen bleiben weg; Dateifelder nur, wenn
  „Dateifelder mit ihren Dateien zeigen“ angekreuzt ist – dann lassen sich
  ihre Dateien auch über den Link herunterladen. Eine Ansicht, deren Filter
  in andere Tabellen schaut, lässt sich nicht teilen.
- **Als Daten** (seit 1.2; Excel seit 1.3): Ist „Datensätze auch als
  CSV, JSON und Excel geben“ angekreuzt, gibt der Link dieselben
  Datensätze und Felder unter seiner Adresse mit `/data/records.csv`,
  `/data/records.json` oder `/data/records.xlsx` dahinter (bis
  zu 10 000 Datensätze; Dateien beim Namen). Sonst antworten diese
  Adressen „nicht gefunden“.
- **Die Adresse** wird einmal gezeigt, wenn der Link angelegt wird, wie ein
  API-Schlüssel. Wer sie hat, sieht die Datensätze; geben Sie sie in diesem
  Bewusstsein weiter. Ein Link kann an einem gewählten Tag enden, und
  **„Widerrufen“** beendet ihn sofort.
- Solange es einen Link gibt, lassen sich die Felder, die sein Filter
  nennt, nicht umbenennen, im Typ ändern oder in den Papierkorb legen (die
  Meldung nennt den Link).
- Auch Skripte können Links anlegen: `nx.share.view(tabelle, ansicht, {
  label, expires, files, data })` – nur für Administratoren – gibt `{ url }`.
- Öffentliche Links sind nicht in Sicherungen: ein wiederhergestellter
  Arbeitsbereich hat keine.

## KI (ab 1.1)

Hat die Installation ein Sprachmodell (Betriebshandbuch, „AI“), können die
Administratoren eines Arbeitsbereichs die KI-Funktionen einschalten:
Einstellungen des Arbeitsbereichs, **„KI“**. Dort können sie auch weniger
Anfragen je Stunde erlauben als die Installation, das Modell mit einer
eigenen Frage ausprobieren und das Protokoll der Anfragen des
Arbeitsbereichs lesen – wer wofür gefragt hat, der Anfang der Frage und
der Antwort.

Das Modell ändert nie selbst etwas und sieht keine Datensätze, außer ein
Skript schickt sie ihm: Was es vorschlägt, wird geprüft wie alles, was Sie
eingeben, und geht durch dieselben Berechtigungen.

- **Tabellen vorschlagen** (die Seite einer App, für Administratoren):
  Beschreiben Sie, was die App enthalten soll – „Lieferanten mit Name,
  Adresse und einer Bewertung von A bis C; jeder Artikel hat einen
  Lieferanten“. Das Modell sieht Namen und Typen der vorhandenen Tabellen
  und schlägt neue Tabellen mit Feldern und neue Felder vorhandener
  Tabellen vor (ein Vorschlag fügt nur hinzu; er benennt nie um und
  entfernt nichts). Jeder Punkt wird geprüft, als legten Sie ihn selbst
  an; was nicht angelegt werden kann, ist nicht gewählt und sagt, warum.
  Wählen Sie, was Sie möchten, und „Gewähltes anlegen“: Alles wird
  angelegt oder – scheitert ein Punkt – nichts. Mit „Vorgeschlagene
  Tabellen und Felder ohne Prüfung anlegen“ in den KI-Einstellungen wird
  ein Vorschlag, der als Ganzes angelegt werden kann, sofort angelegt.
- **Ein Filter aus einem Satz** (der Filter-Baukasten einer Ansicht, für
  alle, die die Ansicht lesen): „Schrauben billiger als 5, gekauft seit
  November“ wird zu Bedingungen im Baukasten – Felder, Vergleiche und
  Werte, die Sie sehen und ändern können. Gefiltert wird erst, wenn Sie
  „Anwenden“ wählen. Das Modell sieht Namen und Typen der Felder, die Sie
  lesen dürfen, die Bezeichnungen ihrer Optionen und das heutige Datum,
  keine Datensätze.
- **Ein Skript schreiben** (der Skript-Editor, für Administratoren): „Mit
  KI schreiben“ schreibt das Skript aus seinem Entwurf und Ihrer Anfrage
  neu und kennt dabei, was `nx` dieser App bietet. Das Ergebnis ist der
  Entwurf, vom Editor geprüft wie Ihre eigene Eingabe, und wird erst
  veröffentlicht, wenn Sie es veröffentlichen.
- **In Seitenskripten**: `nx.ai.text` und `nx.ai.object` fragen das Modell
  für die Person, für die das Skript läuft ([Skript-Referenz](scripting.md)).

## Für andere Programme

Die REST-API beschreibt die [API-Referenz](api.md) vollständig, das `nx`
der Skripte die [Skript-Referenz](scripting.md); was eine Version stabil
hält, steht unter [Versionen und Kompatibilität](../versioning.md). Diese
drei Dokumente gibt es nur auf Englisch.

- **Ein KI-Assistent** (ab 1.1): Ein Schlüssel mit „Darf von einem
  KI-Assistenten genutzt werden“ lässt einen Assistenten, der MCP (Model
  Context Protocol) spricht, die Datensätze lesen und schreiben, die die
  Rolle des Schlüssels darf, unter `/api/v1/workspace/<n>/mcp`
  ([API-Referenz](api.md#mcp-server)). Löschen braucht seine ausdrückliche
  Bestätigung; jeder Aufruf steht im Sicherheitsprotokoll.
- **API-Schlüssel** (Einstellungen des Arbeitsbereichs): ein Schlüssel
  mit einer Rolle für die REST-API unter `/api/v1/workspace/<n>`. Die
  API-Beschreibung des Schlüssels (OpenAPI) listet, was er kann. Seit 1.3
  druckt sie auch eine Ansicht durch ein Drucklayout als ein PDF (einen
  Bericht), listet die Seiten und veröffentlichten Skripte eines Moduls,
  führt ein Server-Skript als der Schlüssel aus und blättert eine Liste
  mit `offset` wie mit `after`.
- **Die Struktur-API:** Ein Schlüssel mit der Rolle Administrator kann
  zusätzlich den Bereich „Struktur“ bekommen. Er legt dann über die API
  Module, Tabellen und Felder an und ändert sie
  (`POST …/modules/<app>/tables`, `POST …/tables/<table>/fields`, `PATCH`
  und `DELETE` darauf). Jede Änderung antwortet mit ihrem Plan; eine, die
  etwas wegnimmt (ein Feld oder eine Tabelle in den Papierkorb, ein
  Typwechsel, der Werte verliert), geschieht nur mit `"confirm": true`
  (`?confirm=true` beim Löschen) — sonst ist die Antwort 409 mit dem Plan.
- **„Datenbankzugang“** (Einstellungen des Arbeitsbereichs): ein
  Nur-Lese-Zugang zur PostgreSQL-Datenbank für Auswertungswerkzeuge. Er
  liest jeden Datensatz und jedes Feld des Arbeitsbereichs, an den
  Berechtigungsregeln vorbei – geben Sie ihn nur Personen, die alles
  sehen dürfen. Die Betreiber der Installation müssen ihn zuerst
  erlauben.

## Bekannte Unterschiede (1.3)

No50kyear deckt den Funktionsumfang der generischen Low-Code-Datenbank
ab, an der es gemessen wurde (`parity.csv` nennt jede Funktion und die
Tests, die sie halten). Wo es etwas anders oder gar nicht macht:

**Anders entschieden**

- Logik wird in JavaScript geschrieben, Bedingungen und berechnete
  Felder werden durch Zeigen gebaut — es gibt keine Skript- oder
  Formelsprache. Ein berechnetes Feld nimmt die Felder seines eigenen
  Datensatzes, eine Zusammenfassung eine Liste von Verknüpfungen;
  Bedingungen in Formularen prüfen je ein Feld.
- Es gibt keinen E-Mail-Posteingang, keine Felder, die das Ergebnis
  eines Skripts speichern, keine Kontingente oder Verbrauchsanzeige, kein
  Scannen von Barcodes und keine Formate für fortlaufende Nummern.

**Nicht gebaut**

- Vom KI-Modul („KI“, ab 1.1): eine App im Gespräch bauen (ein Vorschlag
  ist eine Anfrage, die vor dem Anlegen geprüft wird), Beispieldaten und
  `nx.ai` in Server-Skripten.
- Der Import aus der generischen Low-Code-Datenbank (kommt zuletzt).
- Netzdiagramme, Treemaps und die anderen Diagrammarten über die neun
  vorhandenen hinaus; Einplanen im Gantt-Diagramm (Daten werden nie für
  Sie verschoben).
- Drucklayouts aus Office- oder ODF-Vorlagen, andere Ausgaben als PDF,
  PDFs mit Kennwort.
- Fertige Konnektoren (Buchhaltung, ERP, Tabellen), Verbindungen einer
  Organisation oder einer Person.
- Skripte, die Rollen geben oder nehmen, XML-Prüfung, Gerätefunktionen
  (Standort, Anruf).
- Ein MSI-Paket für Windows (das Programm richtet sich mit Fragen selbst
  ein: `no50kyear setup`, Betriebshandbuch).

**Über das Produkt hinaus:** Single Sign-on, ein zweiter Anmeldeschritt,
Kommentare und Erwähnungen, geplante Automationen, eingehende und
ausgehende Webhooks, direkter Nur-Lese-Zugang per SQL und das
Strukturprotokoll.
