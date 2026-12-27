# Layout: what goes where

1. [Skeletons](#skeletons)
2. [Which container](#which-container)
3. [Regions of a working tool](#regions-of-a-working-tool)
4. [Measures](#measures)
5. [Alignment and stability](#alignment-and-stability)
6. [Growth](#growth)
7. [Narrow windows and touch](#narrow-windows-and-touch)
8. [Decisions worth copying](#decisions-worth-copying)

## Skeletons

Choose by what the user does with the main object, not by what similar apps look like.

**Collection and detail** – going through many objects and acting on each. The default for working tools. The collection stays in view, the panel shows the selected object, and a click on the next one is all it takes to move on.

```
+---------------------------------------+
| scope, filter, search                 |
+--------------------------+------------+
| collection (stretches)   | detail     |
|                          | (fixed)    |
+--------------------------+------------+
```

The collection is a *list* when order or name matters, a *table* when values are compared across rows, a *board* when objects move through stages, and a *grid* only when the picture identifies the object. Draw objects as cards when they are moved around or differ in content. In a list or table plain rows with a hover state are calmer and show more.

**Document** – one object fills the user's attention for a long time: writing, drawing, reading. The content is in the middle, tools are at the edge, and everything about other objects is out of sight.

```
+---------------------------------------+
| name              tools        finish |
+---------------------------------------+
|          content, readable width      |
+---------------------------------------+
```

**Two sides** – a decision needs two things in view at once: the request and the discussion, the source and the result. Each side scrolls on its own. What applies to both stands in a head that does not scroll.

```
+---------------------------------------+
| identity, decision, options           |
+-------------------+-------------------+
| what it is        | what was said     |
+-------------------+-------------------+
```

**Start** – nothing is open yet. One block in the middle, its content aligned to the left: what this is in a sentence, one main button, the way back to recent work. It replaces the working screen; it does not lie on top of it.

**Steps** – only when the user truly cannot do things in another order and does this once, such as an installation. Everything that is done more than once deserves a screen on which all fields can be seen.

**Overview** – numbers and charts, only if someone looks at them to decide something. Lead with the finding that needs a reaction. If people click straight through it, remove it and start with the collection.

## Which container

Ask in this order and stop at the first yes:

| Question | Container |
| --- | --- |
| Is it one value of something already on the screen? | Edit it in place |
| Is it about the selected object? | Detail panel; if reading needs more room, also a large view of the same object, as a dialog that keeps the panel behind it |
| Does the user need the rest of the screen while doing it? | Panel beside it, never a dialog |
| Is it a choice from a short list, or an action on one object? | Menu at the control or at the pointer |
| Is it needed rarely and finished quickly (settings, archive, all projects)? | Dialog above the dimmed screen |
| Does nothing else matter until it is done? | A screen of its own |

Dialogs open inside the main window. A separate window gets lost behind others and has to be placed by the user.

One level deep is enough. A dialog may ask one question above itself (*Delete this project?*) and nothing more.

## Regions of a working tool

- **Top bar: where am I and what do I see.** From left to right: the product, the open project with its menu, filters, then search on the right. Filters show how many objects they lead to, so that nobody clicks into an empty one. In a desktop app without a system frame its empty part moves the window.
- **Main area: the objects.** The button that adds one stands at the list it adds to, not in a far corner. If the new object lands out of view, the list scrolls to it.
- **Panel: the context.** It is never empty. With a selection it shows the object, without one the project, the folder or the account around it.
- **Lower right corner: finishing and messages.** A button that ends the work on an object can float here when the content above it scrolls, so it is always in the same place. Messages stack above it and never cover it.
- **Navigation on the left** is only worth its width with about five or more areas between which people really switch. With fewer, chips or tabs in the bar are enough.

## Measures

Starting values for a desktop tool with a pointer. Adjust them to the content, then keep them everywhere.

| Part | Size |
| --- | --- |
| Top bar | 52 px |
| Detail panel | 360–400 px |
| Control: button, field, chip | 32 px high |
| Row in a menu | 28 px |
| Menu | 260 px wide |
| Dialog with a list or question | 520 px wide |
| Dialog with tabs | 760 × 480 px, tabs 180 px |
| Large view | window minus 32 px on each side, at most 1200 px |
| Column of cards | at least about 190 px, all equal |
| Toast, tooltip, question | as large as the content needs, up to a maximum (toast 360 px) |
| Line of running text | at most about 75 characters |

Spacing, from close to far. Each step is clearly larger than the one before, so the distance alone shows what belongs together:

| Between | Distance |
| --- | --- |
| Icon and its text, dot and its name | 6–8 px |
| Name of a section and its content | 6 px |
| Cards in a list, buttons side by side | 8 px |
| Parts of the head of an object | 14 px |
| Sections | 18 px |
| Content and the edge of a region | 16–20 px |
| Blocks of a start screen | 24 px |

## Alignment and stability

- **One left edge per region.** Headings, texts, fields and the first icon start on the same line. A borderless button has invisible padding, so shift it outwards by that padding (for example −8 px): its *content* lines up, not its box. The same goes for text fields that show their frame only on hover.
- **Label left, control right** for a list of settings, all controls with the same width. The eye then reads the names in one column and the values in the other.
- **Cards of one kind have one height.** Reserve two lines for the title even if one is used. Lists can then be scanned, and dragging and scrolling can be calculated.
- **Reserve room for what comes and goes:** the scroll bar (about 14 px), a countdown in a button, an arrow that appears when the list overflows, a counter growing from 9 to 10. Whatever shows up later must not push what the user is about to click.
- **Text is cut with an ellipsis, never clipped,** and only the flexible part of a row gives way. Numbers, icons and buttons keep their width. Columns beside the name get only the width their content needs, so that the name is the last thing to be cut.
- **Equal columns share the width equally,** no matter what is in them. A column that grows with its content makes the others move.
- **Center only what stands alone,** such as the block of a start screen. Everything that is read in rows is aligned to the left, numbers that are compared to the right.

## Growth

Decide what happens with ten times as much content before it happens:

- **A row of chips** scrolls sideways. As soon as something is out of view, a button beside it lists all of them, and the selected chip is always scrolled into view. Collapsing the rest behind *3 more* makes chips jump between two places.
- **A list in a menu** offers the ten most useful entries and a last row that opens all of them in a dialog with room.
- **A long list** scrolls within its own region while the heading stays. The heading tells the number of entries.
- **Finished things** leave by themselves after a while and stay retrievable in an archive. The working screen shows work.
- **A panel that gets too long** gets a large view with a second column, not smaller text and not tabs that hide half of the object.

## Narrow windows and touch

Give a desktop window a minimum size at which everything still works (Shive: 960 × 520 px) and test at exactly that size.

On the web the same skeleton has to fold:

- below about 900 px the panel no longer fits beside the collection. It covers the collection, and a way back takes the place of the close button,
- below about 600 px columns of a board become one column with a switch for the stage, and filters scroll sideways,
- on touch screens targets are at least 44 px high, and nothing depends on hover. Whatever hover shows or a right-click offers needs a visible way as well.

Fold by the importance from step 3, not by the position on the screen. A row that gets too narrow moves its second most important fact below the name; dropping the column would hide, for example, that something is overdue. Messages stay as small as their text there too, and at most as wide as the screen without its margins.

## Decisions worth copying

Taken from Shive. Each one had a tempting alternative; the reason is the part that carries over to other apps.

| Question | Chosen | Rejected, because |
| --- | --- | --- |
| Where are the details of a task? | Panel beside the board | A dialog hides the board and has to be closed for every task |
| More room for long texts? | Large view as a dialog with two columns | A wider panel takes the place of the board for good; one wide column is the panel again, with lines too long to read |
| How are two views of one object built? | Shared parts, two arrangements | Showing the panel in a wide dialog keeps an order that was made for one column |
| Where are the settings? | Dialog, opened from the last row of the menu | A page in place of the board loses sight of the work for a single choice |
| How is a card moved by menu? | One menu with sections and headings | Submenus cost a click more and depend on hover timing |
| Where is a new area named? | In the new chip itself | A small window with a field loses the text on a click beside it, while every other field saves |
| Second title bar above the top bar? | No, the top bar is the title bar | It costs height and shows the project name twice |
| Too many areas? | Scrolling strip and a list of all | A second row takes height from the board for something used now and then |
| Which priorities? | Urgent, normal, whenever | P0 to P4 have to be learned |
| Where is a new task written? | An empty task opens in the panel, cursor in the title | A separate form needs a second way to edit and save every field |
