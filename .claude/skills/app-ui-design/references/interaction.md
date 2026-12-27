# Interaction: how it behaves

1. [States of a control](#states-of-a-control)
2. [Which control](#which-control)
3. [Editing text](#editing-text)
4. [Menus](#menus)
5. [Dialogs](#dialogs)
6. [Messages](#messages)
7. [Deleting and other risks](#deleting-and-other-risks)
8. [Speed and loading](#speed-and-loading)
9. [Changes from outside](#changes-from-outside)
10. [Dragging](#dragging)
11. [Keyboard and accessibility](#keyboard-and-accessibility)
12. [Words](#words)

## States of a control

Everything clickable reacts to the pointer and nothing else does. That is how people find out what can be clicked, so a card that lights up without doing anything is a lie.

- Strength grows in this order: rest, hover, selected, pressed. Selection is stronger than hover, because it is still true when the pointer has gone.
- States are overlays of the text colour with a fixed opacity (7, 12 and 18 %). One rule then works on every surface and in both themes.
- Keyboard focus is a clear ring of 2 px in the text colour, independent of hover and selection.
- A disabled control neither reacts nor looks like a main button. Use it only when the reason is obvious or about to pass, such as a countdown. Otherwise leave the control out until it makes sense.
- Pointer shape follows the platform: the arrow over buttons in native Windows apps, the hand over links on the web, the text cursor over text fields everywhere.

## Which control

| The user | Control |
| --- | --- |
| does something | Button with a verb. At most one main button per region |
| does something known from every app (close, delete, search) | Icon button, its name as the tooltip and the accessible name |
| turns something on or off | Check box or switch that applies at once |
| picks one of a few short, fixed values | Select. If changing it is frequent and there is room: two to four chips or segments |
| picks one of several answers that are sentences | Buttons below each other, the recommended one first, then a field for an own answer |
| filters | Chips or tabs with counts, applied at once |
| picks something that exists already | List with search, never typing its name again |
| enters something new | Field, with an example as the placeholder |

An option that other apps do not have gets an info button beside it, with one to three short sentences. It opens on hover and on click, so it also works with the keyboard and on touch screens. Everything else explains itself by its name and place, or it needs a better name.

Placeholders give an example or a hint (*What should be done, and how to tell it is done*). They do not replace the name of the field, because they vanish while typing.

## Editing text

All text fields of an app end an edit in the same way. People learn it once and then stop thinking about it.

| Action | Single line | Several lines |
| --- | --- | --- |
| Click elsewhere, Tab, close the window | saves | saves |
| Enter | saves | new line |
| Ctrl+Enter | saves | saves |
| Esc | restores the old text | restores the old text |

- Edit a text where it stands. No second field somewhere else, no *Edit* mode for the whole screen, and nothing around it jumps.
- The click that ends an edit also does what it was meant for. Clicking *Send back* while a note is being typed saves the note and sends back.
- A save belongs to the object with which the edit began, even if another one is selected by now.
- Emptying a required text restores the old one.
- Something new opens empty with the cursor in its first field. If it is left empty, it disappears without a message.
- Switching to another window does not end an edit.
- Forms with *Save* are right when several values are only valid together, or when sending has consequences outside the app: a payment, a message, a publication. Then keep what was typed on every error.

## Menus

Pictures, measures and the order of the rows are in [own-parts.md](own-parts.md#menus-and-context-menus).

- One menu with sections and headings instead of submenus. The current choice has a check mark.
- A list that grows with use may open beside the menu, from a row with an arrow. One such level, never a second. Open and close it about 250 ms late, so that crossing another row does not lose it.
- Opening a context menu does not change the selection.
- Everything offered on right-click or by dragging is also reachable another way.
- Keyboard: arrows move, Enter chooses, Esc closes, the menu key or Shift+F10 opens.
- The menu stays inside the window and scrolls if it is taller. After closing, the focus returns to where it was.
- An ellipsis marks what needs more input first (*Open project…*).

## Dialogs

- A card above the dimmed main window with a title and a close button. Esc and a click beside it close it as well.
- No *OK* when every choice applies at once. *Cancel* and a verb when the dialog asks a question.
- The keyboard stays inside while it is open. Afterwards everything is as it was: scroll position, selection, focus.
- Settings: tabs on the left, one row per setting, name left, control right. A tab exists only when it has content. The worked example is in [own-parts.md](own-parts.md#settings).
- Messages appear in front of dialogs, otherwise an error is lost behind them.

## Messages

Choose the quietest place that does the job:

1. **Nothing** – the change is visible on the screen.
2. **Empty state** – there is nothing to show yet. Say what to do next and offer it.
3. **Skeleton** – content is loading.
4. **Mark on the element** – a state of this one object, for example *waits for your answer*. A small icon with an accessible name, only where the place of the object does not already say it.
5. **Toast** – a result that needs words or can be undone, and errors of actions that ran in the background.
6. **Text at the field** – input that cannot be accepted in a form with *Save*. Next to the field, saying what is accepted.

A message appears in one place only. A toast sits in the lower right corner, newest at the bottom, and never takes the focus:

- It is as large as what it says, at most 360 px wide. A short one is a single line: title, object, button, close (**Paid** Water, 48.10 – *Undo* – ×). Only when that does not fit does the text wrap and the button move below it. Three words in a large box look like a mistake and cover the screen for nothing.
- Several toasts share the right edge, each with its own width.
- The title names what happened (*Task deleted*), the text gives the cause or the object, and at most one button offers the next step (*Undo*, *Try again*).
- It leaves after about 10 seconds, and not while the pointer is on it. A failed save stays until it is repeated or closed.
- The same message again is counted (×3), not stacked.

An app may define its own places, such as Shive, which shows every error as a toast. What matters is that there is one rule.

## Deleting and other risks

| How bad is a mistake? | Protection |
| --- | --- |
| Can be taken back | Do it at once, offer *Undo* in a toast, keep the data for a while |
| Hard to take back, or a lot at once | Keep it away from everyday actions and confirm it |
| Leaves the app: money, mails, publication | Show exactly what will happen, with amount and recipient, then a button with the verb |

A confirmation says what is lost, what stays, and names the object with a detail that identifies it (folder, number of entries). The buttons are *Cancel* and the action. For the worst case a short wait before the button can be pressed gives time to read; keep the width of the button constant while it counts down.

Actions on many objects take exactly what is shown, so a filter narrows them down. One *Undo* brings all of them back.

## Speed and loading

- The interface reacts within 100 ms. Show the intent first (selection, new place, pressed button) and fill in the content when it arrives.
- Reading and writing files, network and long calculations never run on the thread that draws. Think of the worst realistic case, not of the usual one.
- Writes go into one ordered queue. A failure is reported with a way to repeat it. Nothing is taken back silently, and nothing typed is lost.
- While loading show what is known already, such as the title, and a skeleton in the final layout for the rest. No artificial delay, no spinner alone in an empty area.
- Navigation never waits and is never disabled. A newer click replaces an older one that is still unanswered.

## Changes from outside

Other people, agents or a sync change the data while the user looks at it.

- Changes appear by themselves. A refresh button means that the app does not trust itself.
- They never move the focus, the scroll position or a text being edited.
- Update rows by identity instead of rebuilding the list, or the field in which the user types is destroyed.
- What is new fades in at its place while the others glide aside, so the eye can follow.

## Dragging

- The dragged object is the object itself, held where it was taken. It follows the pointer without a jump, the others make room, and it glides into the gap when dropped.
- What is on the screen before the drop is what stays after it.
- Dropped outside of a target it goes back.
- If the text of the object can be selected, drag it by a handle.
- There is always another way: a menu entry or keys.

## Keyboard and accessibility

- Tab reaches everything in reading order. Enter and Space press.
- Shortcuts for the two or three most frequent actions, with the usual keys: Ctrl+N new, Ctrl+F search, Esc one step back.
- Every control has a role and a name. The name of an icon button is its tooltip.
- Icons that carry a state have a name, decorative ones are hidden from screen readers.
- Text contrast is at least 4.5:1, icons that carry meaning 3:1, on hovered and selected surfaces too.
- Motion is reduced when the system asks for it.

## Words

- Name things as the user knows them, not as the code does. *Send back*, not *Set status to 0*.
- A button says what happens: *Accept*, *Send back*, *Copy agent command*. Not *OK*, *Submit* or *Yes*.
- One thing has one name everywhere: the button *Archive* leads to the message *Task archived* and to the list *Archived tasks*.
- Sentence case, no exclamation marks, no apologies, no jokes in errors.
- An error names what happened and what to do: *Problem with the board file. It is used by another program.* – *Try again*.
- An empty screen invites: *Choose a project or connect an agent*, with a button for each.
- Every text can be translated and has room to grow. Build sentences from whole phrases with placeholders, not from pieces, and avoid plurals inside them (*tasks: 3*) where the language makes them hard.
