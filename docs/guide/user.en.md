# User guide (0.9)

No50kyear keeps your data in tables that you build yourself — without
programming — and that several people work in at once, each seeing and
changing what they are allowed to.

This guide follows the pages. Words in “quotes” are what the pages say.

## The parts

- An **organization** holds people's custom roles and its workspaces.
- A **workspace** is one body of data with its members. Everything below
  is inside one workspace.
- An **app** is a group of tables, with an icon and a colour.
- A **table** has **fields** (its columns) and **records** (its rows).
- A **view** is a way to look at a table: which columns, in which order,
  filtered and grouped how.

Every table, field and view has a name for people and an internal name
(letters, digits, underscores) that addresses and the API use. The name
can change at any time; so can the internal name, but links you saved
then point nowhere.

## Starting

Sign in. The start page lists your workspaces. An administrator of an
organization can make a workspace there, and can install the sample
“Inventory” to look around in: items, categories, storage locations,
suppliers, purchase orders, order lines and stock movements. Its
purchase orders have a board by their state (“By state”), a calendar of
their deliveries (“Deliveries”) and a print layout (“Purchase order”);
its storage locations print a “Stock list”.

The page of a workspace shows its search, your bookmarks, what changed
lately — the newest changes of records you may read, each leading to its
record, and “History of the workspace” for all of them — the newest files
of the documents area in folders you see, and its apps.

Your name, language (English or German), time zone and password are
under your name at the top right.

### Signing in safely

On the same page ("Your account"):

- **"Second step when signing in"**: "Set up" shows a picture to scan
  with an authenticator app on your phone (Aegis, FreeOTP, Google
  Authenticator, a password manager …). Type the six-digit code the app
  shows and "Turn on". From then on, signing in asks for your password
  and then for the code of the moment. You get ten recovery codes once:
  each signs you in one time without the app — keep them somewhere safe.
  "New recovery codes" (with a code from the app) replaces them; "Turn
  off" (with your password) ends the second step. Turning it on signs
  you out in every other browser.
- **"Where you are signed in"** lists every browser that is signed in
  with your account, with its address and when it was last used. "Sign
  out" ends one of them, "Sign out everywhere else" all but this one. If
  you see one you do not know, sign it out and change your password.

Lost phone and recovery codes? Whoever runs the installation can turn the
second step off for you (operator guide, "Administrator accounts").

**Single sign-on** (since 1.0): if the installation uses a sign-in
service of your company, the sign-in page has a second button, "Sign in
with …". It takes you to that service and back, signed in. The first
time, your account here is found by your e-mail address (the service must
say it is verified) and from then on by the service alone; if you have no
account yet, the installation may make one for you or ask for an
invitation. The second step of this page is not asked then: the service
has its own. Some installations let only their administrators sign in
with a password.

## Looking at records

Open an app, then a table. You see its first view as a grid.

- **Sort:** click the head of a column; again for the other direction.
  A choice is ordered by the order of its options, a person by name, a
  linked record by its label. Up to three sort keys can be set in the
  view's settings.
- **Search:** the box above the grid finds the records that have your
  words in a searchable field. A word may be the beginning of one; from
  three letters on, text inside a word is found too (“olt” finds
  “Bolt”). The search box on the workspace's page searches every table.
- **Filter:** choose a field, a test (“contains”, “is”, “greater than”
  …) and a value. “More conditions …” opens the filter builder, where
  conditions are combined with “All of these” and “Any of these”.
- **Groups:** a view can show its records in groups (by up to two
  fields), each with its number of records and the totals of the footer.
- **Footer:** number of records and, per column, filled / sum / average
  / smallest / largest.
- **Saved views** are the tabs above the grid. What you sorted, filtered
  and grouped is in the address of the page: you can bookmark it or send
  it. Administrators save it as a view (“⚙”).
- **Columns by dragging** (since 1.3, administrators): drag the right
  edge of a column's head to make it narrower or wider, a head onto
  another to move its column there. Either is saved in the view at once,
  as its settings would save it.
- **Calculated columns of a view** (since 1.3, administrators): in the
  view's settings, “New calculated column” opens the formula builder of
  calculated fields; the column is worked out for each row from the
  fields the person looking reads, in this view only. Up to five a view.
  It is not stored, so it is not sorted, filtered, summed in the footer,
  exported or given through the API — a calculated field does those.

## Boards

A view can be a board instead of a grid (since 0.2): a column of cards
for every value of one field — a single choice, a person, or a link to
one record. An administrator turns a view into a board in its settings
("Board": the field to make columns of, and optionally a number field to
sum up per column). The cards show the view's columns, the first as
their title; a click on the title opens the record.

Drag a card to another column and the record gets that column's value —
if you may edit the field. Drag it up or down to order the cards; every
board keeps its own order. A column shows up to 100 cards and says how
many more there are; filter or search to see the others.

## Calendars

A view can be a calendar instead of a grid (since 0.2). An administrator
chooses in the view's settings ("Calendar") the date or date-time field
where a record begins, optionally a field of the same type where it ends,
and optionally a single-choice field whose option colours the entries
get. Every record is shown on the days from its start to its end; a
record without an end is on one day. A date-time is shown in your time
zone, with its time on the first day.

The calendar shows a month or a week; the arrows go back and ahead, and
"Today" comes back. The address says where the calendar stands, so a
link to it opens the same month. Drag an entry to another day and its
start and end move by as many days, a date-time keeping its time of day
— if you may edit both fields. The "+" of a day opens a new record with
that day as its start. A month or a week shows up to 500 records; filter
to see the others.

Since 0.4 the start can be an **appointment** field, which is start and
end in one: the entry is on every day of the appointment (one that ends at
midnight is not on the next day). The last day of an entry that has an
end has a handle at its right edge: drag it to another day and the entry
ends there, at the same time of day — an end before the start is refused.

## Gantt charts (since 0.6)

A view can be a Gantt chart. An administrator chooses in the view's
settings ("Gantt chart") where the bars begin — a date, date-time or
appointment field — and optionally where they end, a number field that
says how much of a record is done (0 to 100, drawn as the darker part of
its bar), a link of the table to itself whose records a record waits for
(a link to one record, or a list of many to many), a field to group the
rows by (a single choice, a user or a link to one record) and a single
choice whose colours the bars get.

Every record is a row, with a bar from its first to its last day; today
is a red line. "Days", "Weeks" and "Months" change the scale, the arrows
go back and ahead, and the address says where the chart stands. A chart
shows up to 300 records; filter to see the others.

If you may edit the dates, drag a bar sideways to move it — start and
end move by as many days — and drag its right edge to change its end;
an end before the start is refused. If you may edit the link, drag the
dot behind a bar onto another bar: that one now waits for the first,
and an arrow shows it. Click an arrow to take that dependency away. With
a link to one record, a record waits for one other only, and drawing a
new arrow replaces the old one. A click on a bar or on a name opens the
record. A Gantt chart can be a component of a page, like any view.

Since 1.2: a yes / no field can make records **milestones** (a diamond
on their start); a **planned start** (and end) of the start's type is
drawn as a thin line under the bar, so you see how far a task moved; and
“Mark the critical path” outlines in red the records, linked by
dependencies, that have no day of room before the last end — a day
later for any of them is a day later for the end. It is worked out from
the records shown; nothing is scheduled for you.

## Maps (since 0.6)

A view can be a map. An administrator chooses in the view's settings
("Map") the location field whose places are shown, and optionally a
single choice whose colours the points get. Every record of the view
with a point in that field is a point on the map, as you may read it;
records that lie close together at the current zoom are one circle with
their number — click it to zoom in. Click a point to see the columns of
the view (the first as its title) and "Open" to open the record. The
map first shows all the points, then fetches what is in sight whenever
it is moved. It reads up to 5,000 records; filter to see the others.

A map needs map tiles, which the operator configures (see the operator
guide, `[map]`). Without them the view lists the records' addresses and
coordinates in a table instead. A map can be a component of a page.

## Galleries, charts and pivot tables

Since 0.4 a view can also be one of these; an administrator sets it in
the view's settings. Each reads the records the view's filter leaves, as
you may read them, like the grid of the view.

- A **gallery** shows a card for each record: the first picture of a
  file or signature field on top (“Picture from”), the first column of
  the view as the title and the other columns below. A card opens the
  record. A gallery shows the first 200 records.
- A **chart** has a bar, a point of a line or a slice of a pie for each
  value of a field (“One mark for each value of”), as big as the number of
  its records or the sum, average, smallest or largest value of a number
  field (“Size”). Hovering over a mark shows its value; “As a table”
  below has the same numbers with the total. A bar or line chart draws
  the first 50 groups, a pie the first 12 and only what is more than zero.
  Since 1.2 a chart can also be an **area**, a **funnel** (the groups in
  their order, centred), **stacked bars** or a **heat map** (each group
  split by a second field, “Split by”: a part of the bar, or a cell that
  is the darker the more it holds), a **scatter** chart (each group a
  point at its size across and a second size upwards) or a **gauge** (the
  total of the view against a goal you type).
- A **pivot table** has the values of one field down and of another
  across, and in each cell the number of records with both, or the sum,
  average, smallest or largest value of a number field — with the total
  of each row, of each column and of all. The totals are worked out from
  the records themselves: the average of a row is the average of its
  records, not of its cells. Records without a value of a field are in a
  row or column “(none)”. Up to 40 columns are shown.

## While others work

A page that shows a table follows what others change (since 0.2). A row
someone else changed is replaced by itself. New records are not pushed
into your page: a line above the grid says that the table has changed
and offers the current state. If you have a record's form open and the
record changes meanwhile, the form says so and offers to load it again —
saving an older form is refused in any case.


### Comments, mentions, bookmarks (since 0.4)

- **Comments:** under the form of a record, everyone who may read the
  record reads its comments and can write one — viewers too. A comment is
  removed by whoever wrote it or by an administrator; comments are not
  changed afterwards. A comment is seen by exactly those who may read its
  record: when the rules change, so does who sees it.
- **Mentions:** “Mention someone” under the comment lists the members of
  the workspace; those ticked are told. There is no `@` to type.
- **Notifications:** “Notifications” at the top, with the number not read
  yet, lists who mentioned you where, with the comment — or only that you
  were mentioned, if you may not open that record. “Open” leads to the
  record and marks it read. With a mail server, each mention is also
  mailed: who, in which workspace and table, and the link — nothing of the
  record or the comment.
- **Bookmarks:** “☆ Bookmark” at the top keeps the page you are on as it
  is — a view with its filter, search and order, a record, a page with its
  parameters — under its title. Your bookmarks are listed on the start
  page of the workspace; nobody else sees them. A bookmark is only an
  address: what it shows is decided when it is opened.

## Changing records

Whether you see the following depends on your role and the table's
rules.

- **In the grid:** double-click a cell (or press Enter on it), type,
  press Enter. Escape leaves it as it was. If the value does not fit —
  letters in a number — the cell says so and keeps its value.
- **Several cells at once:** Shift with an arrow key, Shift+click or a
  drag with the mouse marks a range of cells. Ctrl+C copies it as text
  with tabs, which a spreadsheet takes as it is; Ctrl+V pastes such text
  from the marked cell on (one value pasted into a range goes into every
  cell of it). Ctrl+D fills the first row of the range down, Delete
  empties it, Ctrl+X copies and empties it. Cells you may not
  change, files, rich text and places are left out, and a paste does not
  add records: what reaches past the last row shown is left out, and the
  grid says so. Everything of one paste is saved together — if one cell
  does not fit or a record was changed by someone else, nothing is saved
  and the cells are marked. At most 1 000 cells at once.
- **Ctrl+Z** takes back the last change made in the grid of this page,
  once, unless someone changed those records since.
- **Ticking rows:** Shift+click on a tick ticks every row between it and
  the one ticked before.
- **Columns that stay:** the first column stays in place when the grid is
  scrolled sideways; in the view's settings an administrator chooses how
  many (none to three). The keys are listed under “Keyboard” below the
  grid.
- **In the form:** “↗” at the start of a row opens the record in the
  panel on the right. “Save” saves the whole form. If someone else
  changed the record in the meantime, you are told and nothing is
  overwritten.
- **“New record”** opens an empty form.
- **Delete:** “×” in the row, or tick several rows and “Delete the
  ticked records”. A record that others link to stays, unless the link
  says otherwise (see “Links”).
- **“Change all …”** sets one field of every record the view shows —
  with its filter and search — to one value, or deletes them all after
  you confirmed their number. All or nothing, at most 10 000.
- **“Duplicate”** in the form makes a copy, with or without the records
  of its lists.
- **History:** the tab “History” of a record shows who changed what and
  when, and can put an earlier value back. The workspace has a history
  of everything. Since 1.2 an administrator brings a deleted record back
  from the history of the workspace or its own: “Bring back as a new
  record” makes a new record (with a new number) from the values the
  deletion kept — a link to a record that is gone stays empty, lists of
  links are not kept.

## Field types

Text, Long text, Rich text, Number (exact decimals), Yes / No, Date,
Time, Date and time, Appointment, Duration, Choice, Multiple choice, Choice from a
table, Several choices from a table, E-mail, Phone, Web address, User, Link to
a record, List of linked records, File, Several files, Signature, Location, Colour,
Icon.

- A **choice** has options you name, order, colour, give an icon (an
  emoji, shown before the label) and archive. Several new options can be
  typed at once, one per line, under "Add several" — or, since 1.3, as a
  JSON list of labels or of objects with `label`, `color` and `icon`
  (`["Small", {"label": "Large", "color": "red"}]`). An archived option
  stays in the records that have it and is not offered for new ones.
- **E-mail, phone and web address** must look like one.
- **Rich text** (since 0.2) is written in the record form with buttons
  for bold, italic, underlined, struck through, headings, paragraphs,
  lists, quotations and links. What is kept: paragraphs, two levels of
  heading, lists, quotations, preformatted text, line breaks, bold,
  italic, underlined, struck-through and code, and links to `http`,
  `https` and `mailto` addresses. Everything else — colours, fonts,
  pictures, tables, scripts — is taken out when the record is saved,
  whether it was typed, pasted, imported or sent through the REST API. A
  grid cell, a card and a calendar entry show the words without
  formatting; the search finds the words, not the formatting. Rich text
  cannot be sorted, grouped or filtered by. A field becomes rich text, or
  stops being it, only while its table has no records.
- A **location** (since 0.2) is an address, a point, or both. The record
  form has a line for the address and two boxes for latitude and
  longitude in degrees (WGS 84; a comma works in place of the point).
  Latitude goes from -90 to 90, longitude from -180 to 180, and a point
  needs both. If your administrator has set up a map (operator guide,
  “Maps”), a click on the map beside them sets the point. A cell shows
  `address (latitude, longitude)`; that is also how a location is
  written in an export and read in an import (the address alone, or
  `latitude, longitude` alone, works too). The search finds the address.
  A view can ask whether a location “is set” or “is empty”; it cannot be
  sorted or grouped by, and it has no default value. A field becomes a
  location, or stops being one, only while its table has no records.
- An **appointment** (since 0.4) runs from a start to an end, which is
  later; the end itself is not part of it, so one appointment can end at
  10:00 and the next begin then. The record form has two inputs; in a
  cell it is typed on one line, `15.7.2026 14:00 – 15:30` (the end as a
  time only is on the day of the start, or the day after if it is not
  later: `22:00 – 02:00`), and that is how it is shown, in your time
  zone. An export writes it as two instants in UTC with `/` between them,
  which an import reads back. In the field settings, **no two
  appointments overlap** can be asked for, among all records or among
  those with the same value of another field (the same room, the same
  person); a record whose appointment would overlap another is refused.
  The rule is checked against the records there are once it is saved: if
  two of them overlap already, the structure log says so and the rule is
  not in force. The field it is counted by keeps its name and type and
  cannot go to the trash while the rule names it. An appointment can be
  sorted by (by its start), not grouped or filtered by in this release,
  and has no default.
- A **duration** (since 0.4) is a number of hours, minutes and seconds,
  shown as `1:30` (`0:00:45` with seconds, `-0:10` back in time). It is
  typed as `1:30` or `1:30:15`, or as a number with a unit: `90 min`,
  `1,5 h`, `2 h 15 min`, `1 Std. 30 Min.`, `2 days`; a number alone is
  hours. The REST API sends whole seconds.
- A **colour** (since 0.4) is picked from sixteen in the record form, or
  typed as `#rrggbb` (`#37d` is short for `#3377dd`). An **icon** is
  picked from a set of drawn icons, or typed by its name in English or
  German. Both can be filtered by (“is”, “is empty”).
- A **signature** (since 0.4) is drawn on the pad of the record form with
  a mouse, a pen or a finger; when the line ends it is stored as a
  picture, and saving the form puts it into the record. “Clear” starts
  again. It is kept like a file (only a PNG the writer drew can be put
  there) and shown as the picture.
- A **choice from a table** (since 0.4) offers records of another table:
  all of them, or those a view of it shows (its filter), and of those
  only the ones that **match** the record — whose field has the same value
  as a field of this record, for example the rooms of the record's
  building. Both are set in the field settings; the fields of a match
  must hold the same kind of single value (two links: to the same table).
  You are offered only records you may see, and a value that is not on
  offer is refused, also through the REST API; what a record holds
  already stays even if it would not be offered any more. **Several
  choices from a table** is the same with several records. A value is
  shown by the record's label and leads to it; a record that is deleted
  later stays as its number. They cannot be sorted, grouped or filtered
  by in this release.
- A **user** field names a member of the workspace.
- **Files** are uploaded in the form; pictures get a thumbnail. A file
  is seen by whoever can read a record that holds it.

## Links

A “Link to a record” points from one table to a record of another (or
the same) table. The other table gets a “List of linked records”
automatically. “Many to many” makes a list on both sides.

- In the form you pick the linked record from a list with a search box;
  in the grid you can type its label or `#` and its number.
- The form of a record shows the records that link to it as a small
  grid, and “Add a record to …” starts a new one with the link filled
  in.
- **Changing in place** (since 1.3): “✎” on a row of that grid, and
  “Change here” on a linked record a form layout shows, turn it into a
  small editor of its simple fields (texts, numbers, dates, choices,
  yes / no), saved on its own with that record's revision — the form
  around it is not saved with it. Only for whoever may change that record.
- The settings of a link say what happens when the linked record is
  deleted: not while records link to it; empty the link; or delete the
  linking records too. The last happens only if you may delete all of
  those yourself.
- A table whose records are deleted with a linked record that way is a
  **subtable** of the other: since 1.3 the app's page lists it under
  that table, indented.

## Documents (since 0.7)

**Documents** in the navigation of a workspace holds files that belong
to no record, in folders, and finds files by name and by the text in
them.

- **Folders:** editors and administrators make folders (in folders, up
  to eight deep), rename them, and delete them when they are empty. An
  administrator can limit a folder to some roles under “Folder settings”;
  a folder inside it is limited with it. Everyone who sees a folder can
  open and download its files.
- **Adding files:** in a folder, “Add files” uploads one or more files
  and files them there (editors and administrators). On the page of a
  file, an editor moves it to another folder or takes it out of the
  documents; a file that no folder and no record holds is deleted at
  night.
- **Search:** finds files by their name or by the text in them (plain
  text files and PDFs; the text is read shortly after the upload): those
  in folders you see and those of records you may read — the files of
  records appear only in the search, marked “in records”.
- **A file's page** shows the records that hold it, as far as you may
  read them, with links to them.
- **Links:** “Make a link” gives the file to anyone who has the address,
  without signing in, for 1 to 90 days. The address is shown once; “End
  the links” ends yours (an administrator's, all of them). A link also
  ends when whoever made it leaves the workspace. Scripts make and end
  links with `nx.files.share(id, { days })` and `nx.files.unshare(id)`.

## Import and export

**Export:** “CSV”, “XLSX” or “JSON” above the grid gives you the view as
it is shown — filter, order, search, columns. A view with more than
20 000 records is written in the background and offered on a page when
it is done; the file is kept for one day.

**Import:** “Import …” takes a CSV file, an Excel workbook (its first
sheet) or a JSON array of objects. The first row names the columns.

1. Choose the file.
2. Say which column goes into which field, what happens to a row (new
   record; change an existing one; either), and what a row finds its
   record by (the record number or a unique field).
3. “Check what would happen” really tries it and takes it back: you see
   how many records would be made and changed and which rows are
   refused and why.
4. “Import now”. With refused rows nothing is imported unless you tick
   that the others shall be.

The automations of the table run for every imported row, as for a record
made in a form. An administrator can tick “Without the automations of
the table” before the check: then they do not run for these rows, and
the audit log notes who imported what this way.

An empty cell means empty. Importing the same file twice changes
nothing. A file with more than 20 000 rows is imported in the
background: the check looks at its first 1 000 rows, the rows that can
be written are written, the others are listed with their row number.
A file may have at most 500 000 rows and 200 columns, and at most 10
million filled cells in all.

## Printing

A table can have print layouts: how one of its records is printed as a
PDF — a purchase order, a delivery note, a label.

- **Printing a record:** the record form lists, under “Documents”, the
  layouts you may print with. A click opens the PDF in a new tab.
  “Keep” puts the PDF into a file field of the record instead, where it
  stays with the record (you need the right to change the record).
- **Every record of a view:** “Print every record shown …” above the
  grid makes one PDF of all records the view shows — with its filter,
  search and order — each record starting on a page of its own, with its
  own page numbers. Tick “with the PDFs of the records” to have the PDFs
  in the records' file fields follow each record. It is made in the
  background; the page that opens offers the file when it is done (up to
  2 000 records; the file is kept for a day).
- **What is printed** is what you may read: a field you may not read is
  left out, and so is a list whose condition names one. Dates and
  numbers are written as your language writes them, and so are the
  texts of the layout where they have a translation.

**Designing a layout** (administrators): “Print layouts …” on the page
of a table's fields. A page has a header and a footer, printed on every
page, and a body between them. Each holds blocks, one under the other:

- *Text* — `{name}` in it stands for the value of the field with that
  internal name. A second text for the other language can be given.
- *Fields* — fields with their names, in one to four columns.
- *Picture* — the first picture of a file field.
- *List* (body only) — the records of a list of links as a table that
  continues over pages, its head repeated, with a column per field and
  under it a sum, an average, a count, the smallest or the largest. The
  condition and order can be taken from a view of the other table.
- *Columns* — blocks side by side. *Space*, *Page break*, *Page number*
  (“Page 1 of 3”).

**Placing blocks freely** (since 0.9): “Place” on a text, fields, a
picture or the page number takes it out of the flow and puts it at a
spot of its part. Under each part its area is drawn at scale with a
grid (“Grid (mm)” under “Page”: 1, 2, 5 or 10 mm); drag a placed block
to move it and pull its corner to resize it, or type “From the left”,
“From the top”, the width and the height in millimetres. A block with a
height is cut off where its text does not fit; without one it is as
high as it needs. Placed blocks of the header and footer stand on every
page (the part needs a height); those of the body stand on the first
page, and the blocks that flow begin below the lowest of them — the
place for an address window or a box of order details above a list.
“Back into the flow” puts a block at the end of its part again. Lists,
columns, spaces and page breaks always flow.

“Preview” shows a record — the first, or the one whose number you give —
through the layout as the form has it, without saving. “Who may print
with it”: everyone who reads the table, or only some roles.
Administrators always may.

## Building (administrators of a workspace)

- **Apps and tables:** “New app” on the workspace's page, “New table” on
  the app's page. There (since 1.2) “Order of the tables” numbers them
  and hides some from members who do not build — hiding is no
  permission: the address still works, as the rules allow. In the app's
  settings, “Show members who do not build only the pages of this app”
  leaves out its tables and the app navigation for them.
- **What a table keeps** (since 1.2, on its fields page): “Keep no
  history of changes” stops new entries (what is there stays until it
  ages out, and nothing can be restored from it); “No file fields” keeps
  file fields off the table — while it has one, it cannot be switched on.
- **Fields:** “Fields” under the grid, or “+” at the end of the grid's
  head. A field can be required, unique, indexed, searchable, and have a
  default. Changing the type of a field that has values is done in the
  background, value by value; what cannot be converted becomes empty and
  you are told how many before you confirm.
- **Trash:** a field or table you remove goes to the trash first, with
  its values, and can be taken out again. Deleting it from the trash is
  final. Before a field goes, the page lists what uses it.
- **Form:** “Form” on the fields page arranges the record form: tabs,
  sections of one to four columns, headings.
- **Names in the other language:** tables, fields and views can have a
  second name, shown to people who use that language.
- **“Structure changes”** lists every change of structure with who made
  it.
- **“Backups”** (since 0.9) lists the backups of the workspace that the
  instance keeps — one is written every night, if whoever runs it set a
  directory for them — with the time and size of each. “Back up now”
  writes one at once; a click on the time downloads it. “Restore as a new
  workspace” makes a workspace of the organization from it, beside this
  one (for administrators of the organization). “Put in the place of this
  workspace” replaces its apps, tables, records, history, views and files
  by those of the backup — only with the box ticked that says so; members,
  API keys and the database login stay. Writing and downloading a backup
  are in the audit log.

### Calculated fields, rollups, highlighting, form conditions (since 0.4)

- **Calculated field:** tick “Calculated by a formula” when you make a
  number, text, yes / no, date, time or date-and-time field. The formula
  is put together part by part — a field of the record, a number, a text,
  a date, a sum, difference, product or quotient, a negative, a rounding,
  texts joined, the first part with a value, “if … then … else” with one
  test. There is nothing to type in a formula language. The database
  works the value out whenever a record changes, for the records there
  are too; nobody writes it. A quotient is cut after ten decimal places;
  dividing by zero, or by an empty field, gives no value. A formula is
  made of the record's own fields, not of other calculated fields or of
  other tables. The fields it uses keep their names and types and cannot
  go to the trash while it uses them. “Stop calculating” turns the field
  into an ordinary one that keeps its values. A field is calculated from
  the start or never.
- **Summed up from linked records (rollup):** in the settings of an empty
  number, text or date field, choose a list of links of the table and
  what to make of its records: their number, or the sum, average,
  smallest, largest or first value of one of their fields, or their texts
  joined with “; ”. The value is worked out when it is read, from the
  records **you** may see — someone who sees fewer lines sees a smaller
  sum. Nobody writes it; views can filter by it but not order or group by
  it.
- **Highlight** (view settings): up to five rules, each one test of one
  field and a colour, for the whole row or only that field's cell. The
  first rule that holds counts.
- **Form conditions** (the form designer): a field can be **shown only
  if** one test of another field holds, and **changed only if** another
  holds. The form follows while you type; when the record is saved the
  server decides again: a field that is not shown keeps what it had, a
  change to a field that may not be changed now is refused. These
  conditions belong to the form; a cell of the grid or the REST API is
  held to the permissions of the table, not to them.
- **Since 1.2** a whole **section** can be shown only if one test holds;
  its fields are then treated like fields that are not shown. Items and
  sections are **dragged** by their handle (⠿) in the designer; the
  arrows still work. A form can show the **record a link leads to**
  (“the linked record, shown”): a few of its fields as you may read them
  and a link that opens it. Besides the default layout a table can have
  **layouts for roles**: “New layout” with a name, then the roles it is
  for. A member with one of them sees that layout (the first by name if
  several fit); a layout says where things stand, not who may read or
  change them.

### Pages (since 0.4)

A **page** puts several things of an app side by side: a dashboard with
numbers, a chart and a list, a few buttons, an explanation. Pages are
listed on the start page of the app; administrators make them there
(“New page”).

- **Components:** a **text** (paragraph, heading or note), a **view** —
  any saved view, shown as it is: rows (the first few, with a link to the
  whole view), a board, a calendar, a gallery, a chart or a pivot table —
  a **metric** (the number of records, or the sum, average, smallest or
  largest value of a number field, of a whole table or of a view), a
  **button** that runs a button script, an **input**, and three that hold
  other components: a **container**, **tabs** and an **accordion**.
- **Editing:** “Edit page” shows the canvas. Add components from the
  palette, drag one by its handle (⠿) to another place — also into a
  container, a tab or a section — and drag its right edge to make it
  wider or narrower; a page is twelve columns wide. Every change is saved
  at once. “Settings” of a component opens its settings at the side.
- **Inputs and filters:** an input sets a **page parameter** — typed, or
  chosen among the options of a choice field, yes and no, the members or
  the records a link field can lead to. A view or a metric can be
  filtered by parameters: “records whose Category is the parameter
  category”. The parameters are in the address of the page, so a
  filtered dashboard can be bookmarked or sent.
- **What each person sees:** every view and metric reads as the person
  who looks at the page, with the rules of its table and the fields they
  may read — a page shows nobody more than the views would. A page can be
  **hidden** (not listed, opened by its address) and limited to roles.
- **Live:** when records of a table change, the components that show it
  are read again.
- **Not yet:** pages are not translated into the other language, and the
  order of the pages is the order they were made in.

### Scripts (since 0.4)

Administrators write **scripts** in JavaScript for an app: **Scripts**
on the page of the app (every function of `nx`, with examples, is in the
[scripting reference](scripting.md)). A script runs in the browser of whoever uses the
app, with that person's rights — it can do nothing they could not do
through the pages.

- **Kinds:** a **button** script runs when a button that names it is
  pressed; the **on open** script runs whenever a page of the app is
  opened; **global functions** are a module the other scripts import
  with `import { … } from './globals.js';`. An app has one of each of the
  last two and any number of button scripts.
- **On the server** (since 0.5, where the operator has switched server
  scripts on): a script that runs on the server, not in a browser — as
  the automation action “run a script on the server” (it gets the event,
  the table and the record; what it throws refuses the change), on a
  schedule, or for the calls of an inbound webhook (it gets the body).
  Its `nx` works in the same transaction: `nx.table(…).where(…).all()`,
  `nx.record(…)`, `.create(…)`, `record.update(…)`, `record.delete()`,
  `nx.mail.send({ to, subject, text })`; no `nx.ui`, no `nx.http`. It
  imports the global functions like the others, and is stopped if it
  runs too long or uses too much.
- **The editor** checks while you type: a table or field the app does
  not have, a value of the wrong kind, a mistyped function are
  underlined, with the reason when you point at them; completion offers
  the tables and fields of the app (Ctrl+Space). The checking knows the
  tables and fields **you** may use.
- **Draft and published version:** “Save” keeps the draft, which only
  administrators see; “Save and publish” makes it the next version, and
  the newest version is what runs. “Published versions” lists them all;
  an older one can be made the draft again.
- **Buttons:** in the form designer, add “Button: …” to a section, with
  a label; in the settings of a view, “Buttons on the rows” puts up to
  three buttons at the start of each row. A button runs its script with
  the table, the record and the view; until the script is published it
  does nothing.
- **`nx`, what a script can use:** `nx.table('items').where({ status: 1 })
  .orderBy('-stock').limit(20).all()`, `first()`, `get(id)`,
  `create({ … })`; a record has `fields`, `update({ … })`, `delete()`,
  `reload()`. Values are as the REST API has them (an exact number is
  text such as "12.50", a choice is the number of its option). Further:
  `nx.ui.alert / confirm / toast / openRecord / openTable / refresh`,
  `nx.files.url(id)`, `nx.export.csv / xlsx / json(table, view)`,
  `nx.print.record(table, id, layout)`, `nx.user` (id, name, e-mail,
  roles, `hasRole`) and `nx.log`. A refused change throws an error with
  the server's message, which the button shows.
- **What scripts cannot do:** they run in the browser only, so they do
  not run for changes made through the grid, an import or the REST API,
  and anything they check can be gone around by whoever uses the app —
  rules of the table are what protect data.
- **Other servers:** `nx.http(url, { method, headers, body })` asks the
  server to make a request, and answers `status`, `ok`, `headers`, `body`
  and `json()` — but only to addresses the operator allows, and with no
  address allowed (the default) it refuses every one. Redirects are not
  followed, cookies are neither sent nor kept, and both the request and
  the answer may have up to 2 MB, in 15 seconds. Whatever a script sends,
  everyone who uses the app can see and send too: a key for another
  server written into a script is not a secret.

### Custom components (since 0.7)

A **custom component** is a script of the kind “Custom component”: a
JavaScript module with an **HTML template**, **CSS** and the **props** it
takes (names, one per line). Administrators write it under **Scripts**
like the others, with a draft and published versions; a version is the
whole component.

- **Where it is shown:** on a page, as the component “Custom component”
  of the palette, whose settings choose it and give each prop a value
  (text); in a form layout, as “Component: …” across a section, with the
  record of the form. Until it is published, or when it is deleted, its
  place says so.
- **What it gets:** its default export is called once with `ctx`:
  `ctx.root` holds the template (its CSS applies there only),
  `ctx.props` the values, `ctx.params` the parameters of the page,
  `ctx.table` and `ctx.record` the record of a form (as the visitor reads
  it; nothing on a page or for a new record), and `ctx.nx`.
- **In the page (the default):** it runs in a shadow root of its own,
  with all of `nx`, as whoever looks at it — like a button script, it can
  do nothing they could not do through the pages. For code the
  administrators wrote or read.
- **Sandboxed:** for code from elsewhere, tick “Sandboxed”. It then runs
  in a frame of its own that cannot reach the page, the session, cookies
  or the network. Its `nx` only reads records (`nx.table(…)…all()`,
  `first()`, `get(id)`, `nx.record(…)`, as whoever looks at it), shows a
  message (`nx.ui.toast`) and opens a record (`nx.ui.openRecord`); the
  frame grows to the height of what it shows. What it has read it can
  still show or carry away by leaving its frame — give it no data its
  viewers should not see anyway.
- **When it fails:** the error is shown in its place; the rest of the
  page goes on.

### Automations (since 0.5)

An **automation** of a table does something whenever a record of the
table is made, changed or deleted: **Automations** on the page of the
table's fields. It runs on the server, in the same step as the change —
for a change made in a form, the grid, an import or the REST API alike —
and if one of its actions fails or refuses, the change is not made.
The message of a refusal is shown in the language of whoever made the
change.

- **When:** when a record is made, changed or deleted, any of these;
  for a change, optionally only when one of the fields you tick changes.
- **Condition:** tests of fields of the record against values — “is”,
  “is less than”, “is empty” and so on — of which all or one must hold.
  Without a condition it runs every time.
- **Actions,** one after the other: set fields of the record; make a
  record of a table, linked to this one if wanted; set fields of the
  records a link leads to; delete the record or the records a link leads
  to; refuse the change with a message in both languages; **send a
  mail**; **print the record into a file field** with a print layout. A
  field “becomes” a value, or a number “grows by” or “shrinks by” one.
- **Mails** go to the address in an e-mail field, the member a user field
  names, the members with a role, or addresses you type — each address
  once. Subject and text are written in both languages; `{field}` stands
  for the value of a field (`{name}`, `{stock}`). A member gets the mail
  in their language, everyone else in the workspace's. A mail can carry
  the PDF of the record through a print layout. Mails go out only after
  the change is saved; a refused change sends none.
- **Values** are put together by pointing, as in the formula of a
  calculated field: fields of the record, numbers, texts, dates, sums,
  “first with a value”, “if … then … else”, and every field once more as
  it was **before the change** — “Stock grows by Quantity − Quantity
  (before the change)” keeps a stock right when a movement is changed.
- **Acts as** whoever makes the change, with their rights (what they
  may not do, the automation may not do either), or as the automation of
  the workspace, with the role an administrator gives it; the history
  of a record then names “Automation”.
- **Limits:** automations may set one another going — a change one makes
  runs the automations of that record — at most 3 deep, and one change
  sets at most 200 changes going; past that nothing is saved and the
  message names the automations in the chain. An automation never runs
  again for the record it is already running for.
- **Versions:** every save is a version, listed under the editor with who
  saved it and when. An automation can be switched off without being
  deleted, and the automations of a table run in the order of the list
  (“↑” moves one earlier).
- A field or table an automation names can be neither renamed nor
  removed while it does: change the automation first.
- **Webhooks:** “call a webhook” sends the record, as the person who made
  the change reads it, to an address of another system, once the change
  is saved. Webhooks are made in the workspace's settings (“Webhooks”):
  a name and an address; the secret the calls are signed with is shown
  once. Each webhook lists its latest calls — waiting, delivered or
  failed, with what the other side answered — and a call can be sent
  again. The installation calls only addresses its operator allows.
- **Inbound webhooks** (the table's fields page, “Inbound webhooks of
  this table”): an address another system calls with JSON — each call
  makes a record, or changes the one whose key field has the value it
  brings. For each field you say where in the JSON it is (`/item/name`).
  The secret is shown once; the calling system sends it with each call.
  A call acts as the automation of the workspace (it needs a role); the
  page lists the latest calls and why one was refused.
- **On a schedule** instead of on changes: times as a cron expression
  (minute hour day month weekday, “0 6 * * 1-5” is six o'clock every
  weekday) in a time zone. At each time it runs on every record where its
  condition holds — “every morning, set the stock of each item that runs
  low to its order quantity” — as the automation of the workspace (it
  needs its role, see below), at most 200 records and changes a run.
- **Runs:** the editor of an automation lists its latest runs — when,
  who made the change, the record, whether it was done, refused or failed
  (with the message), and how long it took. Runs are kept 30 days,
  refused and failed ones 90.
- **The role of “Automation”** is given on the page **Members** of the
  workspace, under “Automations”: a base role and roles of the
  organization, like a member's. Until it has one, automations that run
  as automation refuse the change.

### Connections to other systems

A **connection** reaches a web service of another system with its
credentials (the workspace's settings, “Connections”; administrators).

- **Made** with a name and a base address (`https://api.example.org/v2`).
  Its page then sets the **authentication** — none, a key in a header
  (`X-API-Key`), a bearer token, user and password, or OAuth 2 client
  credentials (a token address, a client id and, if the service wants
  one, a scope; the credentials are then the client's secret, and a token
  is asked for and used until shortly before it runs out) — a **time
  limit** for a request (1 to 60 seconds, 15 if empty) and its
  **actions**: a name, a method and a path below the base address.
  A name in curly braces in the path (`/customers/{id}`) takes the value
  of that name from the input; the rest of the input goes as the query
  of GET and DELETE and as the JSON body of POST, PUT and PATCH.
- **Actions that read a list** (method GET; “Answer” under the action)
  say where the records are in the answer — a path of names and numbers
  joined by dots, such as `data.items`, or empty when the answer is the
  list — and how the list goes on: one page only, numbered pages (the
  parameter of the page and, if wanted, of the page size), offset and
  limit, a cursor the answer gives for the next page (and where it is,
  such as `meta.next`), or the next page named in the answer's `Link`
  header (it must stay below the base address). Trying such an action on
  the connection's page shows a page of records and a button for the
  next one. Synced tables will read these actions.
- **Credentials** (the key, token or password) are typed on the page and
  then never shown again: they are kept sealed with the installation's
  key, and nobody reads them from the database. Typing new ones replaces
  them; they can be removed.
- **Calling an action:** from an automation (“Call a connection”, with
  the record as the input, once the change is saved), from the scripts
  of pages — `await nx.connection("stock").invoke("item", { id: 7 })`
  answers `{ status, ok, body }`, the body read as JSON where it is JSON —
  and from the page of the connection (“Try an action”, with an input
  typed as JSON). Scripts may call a connection only if its setting
  “Who may call it from page scripts” lets the visitor (administrators
  always; when it is made, administrators only); the credentials never
  reach the browser.
- **The log:** the page shows whether the connection works, its latest
  calls — from where, which record, the status the other side answered,
  how long it took, the request (method and address; never the
  credentials) and the beginning of the answer — and keeps the newest
  1 000. A call an automation set
  going is tried again only when the other side does not answer at all.
- A connection or an action an automation calls cannot be removed.
- The installation calls only addresses its operator allows, and by
  default none in a private network. A backup of
  the workspace carries its connections without their credentials: after
  a restore they are set again.

### Synced tables

A table can take its records from another system, send its own changes
there, or both (the table's builder page, “Sync with another system”;
administrators). It reads a **list** — an action of a connection that
reads a list (see above) — page by page.

- **Settings:** the list, an input for its action if it needs one (a
  JSON object such as `{"status": "active"}`), the **key field** — a
  unique text or number field — and where the key is in a remote record,
  and for each field where its value is: a JSON Pointer such as `/name`
  or `/price/amount` (empty: the sync leaves the field alone). Optionally
  a parameter that gets the start of the last run that went well, for a
  service that can give only what changed since, and a **schedule** (a
  cron expression in a time zone; without one it runs only when asked).
- **A run** finds the record of each remote record by the key and changes
  it, or makes a new one — as an import would, with the same checks and
  automations; records not in the list stay. “Sync now” starts one; one
  runs at a time. A run that stops (a restart, the other side not
  answering) goes on with the page it stood at.
- **Direction:** *read from the other system* (as above), *send to the
  other system*, or *both ways*. A sync that sends needs two actions of
  the connection that send a body (POST, PUT or PATCH): one that makes a
  remote record and answers with it — the sync takes the key from the
  answer, at the key's place — and one that changes the remote record of
  a key; a placeholder in its path, such as `/items/{sku}`, takes the
  value the sync sends at the place of the same name (`/sku`). What is
  sent is a remote record built from the fields at their places: numbers
  as numbers, truth values as such, an empty field as `null`, anything
  else as the text an export writes.
- **Sending:** after reading (both ways) or alone, a run goes through
  the table and sends each record changed here since both sides last
  agreed — a record without a key is made in the other system, which
  gives it its key; the others are changed there. A record the other
  system refuses is in the run's log with the reason and is tried again
  at the next run.
- **When both sides changed a record** since they last agreed, the sync
  decides as you chose: *the other system wins* (its values are taken),
  *this table wins* (the table's values are sent), or *the newer change
  wins* — then say where a remote record says when it changed (a JSON
  Pointer to an RFC 3339 time, such as `/updated_at`); without such a
  time the table wins. Each conflict is counted in the run's log.
- **When a record is gone on one side** (since 1.2): *keep it on the
  other* (the default), *delete it here when the other system no longer
  lists it*, or *delete it on both sides* (both ways; then choose the
  action that deletes a remote record — its path may name only the key,
  such as `DELETE /items/{sku}`). Only records the sync brought or
  matched are deleted here, only after a run that read the whole list
  (not only what changed since the last one), and never when the list
  came back empty. A record that cannot be deleted is in the run's log;
  the log counts what was deleted on either side.
- **The fields the sync fills** can only be changed by it while it only
  reads: in the grid, the form and through the API they are read only.
  A sync that sends leaves them to everyone except the key, which only
  the sync writes. Other fields of the table stay everyone's to write; a
  field the sync fills cannot be renamed, given another type or deleted
  until the sync no longer names it.
- **The log:** each run with what started it, the pages and records it
  read, how many were new, changed, unchanged or not taken, how many it
  sent and how many conflicts it met — with the key and the reason of
  the first 50 not taken. Each page and each record sent is also in the
  log of the connection.
- Ending the sync leaves the records; their fields can then be changed
  again. A connection a synced table reads through cannot be deleted. A
  backup carries the sync; restored, it is off until switched on (the
  credentials of its connection must be set again first), and it knows
  none of the records yet: at its first run both ways, a record found on
  both sides counts as changed on both, and the choice of who wins
  decides.
- Deleting is not carried over in either direction: a record deleted
  here is made again by the next run that reads it, and one gone from
  the other system stays here.

### App bundles and templates (since 0.8)

An app can go from one workspace into another — of this instance or of
another — as a **bundle**: one `.zip` file with its tables and fields,
views, forms, print layouts, permission rules, automations, scripts and
pages.

- **Export:** on the app's page, **Export as a bundle**. Ticked “with its
  records and files”, the bundle holds every record of the app's tables
  and the files they hold — past the permission rules, as an
  administrator reads them; the export is noted in the audit log.
  Without it, only the definitions.
- **What it leaves out:** the people. A bundle names nobody — no
  addresses, no names, no members; what it attributes to someone is
  attributed to whoever imports it. Also left out: the history of the
  records, comments, the documents area, what is in the trash, and
  links to tables of other apps (the link field is not in the bundle).
- **Import:** on the workspace's page, **Import an app**: choose the
  bundle, give the new app a name if you like, **Import**. It becomes a
  new app beside the others, with new numbers inside and everything
  attributed to you. All or nothing: a bundle that cannot be imported
  leaves the workspace as it was.
- **Over an app that is there:** choose “over the app …” under *Into*.
  A newer bundle of the same app is then first compared with it: a page
  lists what it adds (tables, fields, views, …), what it changes and what
  is only here. **Import over the app** writes it: new tables and fields
  are made, and views, form layouts, print layouts, rules, automations,
  scripts and pages of the same names become the bundle's (an automation
  and a script as their next version, their history stays). Nothing is
  taken away, the type of a field is never changed, and no records are
  imported — the app keeps its own.
- **Names:** scripts and definitions name tables by their internal name,
  so a bundle is not imported into a workspace that already has a table
  of one of those names; the message names them. The app itself gets
  `_2`, `_3`, … if its internal name is taken.
- A custom role that the organization here does not have is left out of
  rules and field permissions.

**Templates.** **Templates** on the workspace's page (for its
administrators) is the gallery: the **starter templates** that come with
No50kyear — *Inventory* and *Tasks* — and the **templates of the
organization**. **Install** makes the template a new app here, as an
imported bundle does, with its sample records if you leave “with its
sample records” ticked. On an app's page, **Publish as a template** keeps
its bundle — with its records if you tick that — as a template of the
organization, for the administrators of all its workspaces. Whoever
published a template, and the administrators of the organization, remove
it; apps installed from it stay.

Operators can do the same on the command line (`no50kyear bundle export`
/ `import`, see the operator guide); `no50kyear restore … --adopt` makes
a bundle a workspace of its own.

### The data model (since 0.8)

**Data model** on an app's page (for administrators of the workspace)
draws the app's tables with their fields and the links between them: a
line from the link field to the table it leads to, dashed for many to
many. Tables of other apps that a link reaches stand greyed at the side.

- **Move** a table by dragging it; it stays where it is put, for every
  administrator. Tables not moved yet are placed in rows below.
- **Link** two tables by dragging from the dot at the top right of one
  onto the other: the form **New link** below is filled with the two;
  give the link a name (and the name of its other side), choose “each
  record links to one record” or “many to many”, **Create**.
- **New table** and **New field** below the graph make them as on the
  table's pages; a new choice field goes on to its options. A click on a
  table's name opens its fields, where everything else is set.
- Where the tables stand goes along in backups and bundles.

## Who may do what

Members have a role in the workspace: **Administrator**, **Editor**,
**Viewer** or no access. An organization can define roles of its own and
give them to members per workspace.

**Branding** (since 0.9, on the page of an organization, for its
administrators): the colour of the top bar, the colour of the side
column with the apps, and a logo (PNG, JPEG or WebP, up to 200 KB) shown
beside the name of the workspace on the pages of all its workspaces. The
text on the two bars is black or white, whichever reads better; the
content of the pages keeps its colours.

- **“Members”** (workspace settings): invite someone by e-mail address
  and role. If the installation has no mail server, the page shows the
  link to pass on.
- **“Groups of single sign-on”** (on the same page, if the installation
  reads groups from its sign-in service): a group of the service and the
  role and custom roles it gives in the workspace. People in the group
  become members when they sign in through the service; of several
  groups the strongest role counts and all custom roles. Who is in none
  of the groups any more loses such a membership at the next sign-in.
  These members are marked “By group”; a change saved by hand makes the
  membership one of its own, which the groups leave alone.
- **“Mail”** (workspace settings): the sender name the workspace's mails
  carry and the address answers go to. The address they come from is
  the installation's.
- **“Permissions”** of a table: which roles may read, create, edit and
  delete, each with an optional condition on the record (“only where
  Owner is the current user”). A new table lets every member read and
  editors change.
- **Fields** can be limited to roles for reading and for writing.
- **Apps** can be limited to roles.

Administrators may always do everything. What the rules deny is denied
everywhere: in pages, in exports, in file links and in the API.

## Sharing a view by link (since 0.4)

Administrators of a workspace can let people outside it see the records of
a view, without an account: **“Public links of this view”** at the end of
the view's settings.

- **What a link shows:** the records of the view, in its order, with its
  columns — as the view is when the link is made. The columns, the order
  and the filter are copied; changing the view later does not change the
  link. A link is a plain table, page by page; it cannot change anything,
  search or filter.
- **Which fields:** those of the view whose value is in the record itself
  and that no role list keeps from anyone. Links to other records, users,
  choices from another table, rollups and fields with a reading role list
  are left out; file fields only if “Show file fields, with their files”
  is ticked, and then their files can be downloaded through the link too.
  A view whose filter looks into other tables cannot be shared.
- **As data** (since 1.2; Excel since 1.3): with “Also give its records
  as CSV, JSON and Excel” ticked, the link gives the same records and
  fields at its address followed by `/data/records.csv`,
  `/data/records.json` or `/data/records.xlsx` (at most 10 000
  records; files by name). Without it those addresses answer “not found”.
- **The address** is shown once, when the link is made, like an API key.
  Whoever has it sees the records; pass it on with that in mind. A link can
  end on a day you choose, and **“Revoke”** ends it at once.
- While a link exists, the fields its filter names cannot be renamed,
  retyped or put in the trash (the message names the link).
- Scripts can make links too: `nx.share.view(table, view, { label,
  expires, files, data })` — for administrators only — gives `{ url }`.
- Public links are not in backups: a restored workspace has none.

## AI (since 1.1)

If the installation has a language model (operator guide, “AI”), the
administrators of a workspace can switch the AI functions on: workspace
settings, **“AI”**. There they may also allow fewer requests an hour than
the installation does, try the model with a question of their own, and
read the log of the workspace's requests — who asked, for what, the
beginning of the question and of the answer.

The model never changes anything by itself and never sees records unless
a script sends them: what it proposes is checked like anything you enter
and goes through the same permissions.

- **Propose tables** (the page of an app, for administrators): describe
  what the app should hold — “suppliers with name, address and a rating
  from A to C; each item has a supplier”. The model sees the names and
  types of the tables there are and proposes new tables with fields, and
  new fields of tables there are (a proposal only adds; it never renames
  or removes). Every item is checked as if you made it yourself; what
  cannot be made is not picked and says why. Pick what you want and
  “Make what is picked”: all of it is made, or — if one item fails —
  nothing. With “Apply proposed tables and fields without review” in the
  AI settings, a proposal that can be made as a whole is made at once.
- **A filter from a sentence** (the filter builder of a view, for
  everyone who reads the view): “screws cheaper than 5 bought since
  November” is turned into conditions in the builder — fields, tests and
  values you can see and change. Nothing is filtered until you choose
  “Apply”. The model sees the names and types of the fields you may read,
  the labels of their options and today's date, no records.
- **Write a script** (the script editor, for administrators): “Write with
  AI” writes the script anew from its draft and your request, knowing
  what `nx` offers this app. The result is the draft, checked by the
  editor like your own typing, and is published only when you publish it.
- **In page scripts**: `nx.ai.text` and `nx.ai.object` ask the model for
  the person the script runs for ([scripting reference](scripting.md)).

## For other programs

The REST API is described in full in the [API reference](api.md), the
`nx` of scripts in the [scripting reference](scripting.md); what a
release keeps stable is in [versions and compatibility](../versioning.md).

- **“API keys”** (workspace settings): a key with a role, for the REST
  API under `/api/v1/workspace/<n>`. The page of the key's API
  description (OpenAPI) lists what it can do. Since 1.3 it also prints a
  view through a print layout as one PDF (a report), lists the pages and
  published scripts of a module, runs a server script as the key, and
  pages a list by `offset` as well as by `after`.
- **An AI assistant** (since 1.1): a key with “May be used by an AI
  assistant” lets an assistant that speaks MCP (Model Context Protocol)
  read and write the records the key's role may, at
  `/api/v1/workspace/<n>/mcp` ([API reference](api.md#mcp-server)).
  Deleting needs its explicit confirmation; every call is in the security
  log.
- **The structure API:** a key with the role Administrator can also get
  the scope “structure”. It then makes and changes modules, tables and
  fields through the API (`POST …/modules/<app>/tables`,
  `POST …/tables/<table>/fields`, `PATCH` and `DELETE` on them). Each
  change answers with its plan; one that takes something away (a field or
  a table to the trash, a change of type that loses values) is done only
  with `"confirm": true` (`?confirm=true` for a deletion) — without it the
  answer is 409 with the plan.
- **“Database access”** (workspace settings): a read-only login to the
  PostgreSQL database for reporting tools. It reads every record and
  field of the workspace, past the permission rules — give it only to
  people who may see everything. Whoever runs the installation has to
  allow it first.

## Known differences (1.3)

No50kyear covers the feature set of the generic Low Code Database it was
measured against (`parity.csv` names each feature and the tests that
hold it). Where it does something differently or not at all:

**Decided differently**

- Logic is written in JavaScript, and conditions and calculated fields
  are built by pointing — there is no script or formula language. A
  calculated field takes the fields of its own record, a rollup a list of
  links; conditions of forms test one field each.
- There is no email inbox, no fields that store a script's result, no
  quotas or usage screen, no barcode scanning and no auto-number formats.

**Not built**

- Of the AI module (“AI”, since 1.1): building an app in a conversation
  (a proposal is one request, reviewed before it is made), sample data,
  and `nx.ai` in server scripts.
- The importer from the generic Low Code Database (comes last).
- Radar charts, tree maps and the other chart kinds beyond the nine
  there are; scheduling in the Gantt chart (dates are never moved for
  you).
- Print layouts from Office or ODF templates, other outputs than PDF,
  PDFs with a password.
- Ready-made connectors (accounting, ERP, spreadsheets), connections of
  an organization or of a person.
- Scripts that give or take roles, XML validation, device functions
  (location, phone call).
- An MSI package for Windows (the program installs itself by questions:
  `no50kyear setup`, operator guide).

**Beyond the product:** single sign-on, a second sign-in step, comments
and mentions, scheduled automations, inbound and outbound webhooks,
direct read-only SQL access and the structure log.
