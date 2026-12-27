# Parts the app draws itself: window frame, menus, dialogs

1. [When to draw your own](#when-to-draw-your-own)
2. [Window frame and title bar](#window-frame-and-title-bar)
3. [Menus and context menus](#menus-and-context-menus)
4. [Settings](#settings)
5. [Select, tooltip, scroll bar](#select-tooltip-scroll-bar)
6. [What the toolkit gave for free](#what-the-toolkit-gave-for-free)

Shive draws everything the user sees: the window frame with its buttons, the project menu, context menus, dialogs, drop-down lists, tooltips and toasts. Only the folder picker belongs to Windows. That is why it looks like one thing in both themes. The pictures show the app as it is on `main`; the code is Slint, the structure carries over to any toolkit.

## When to draw your own

Drawing a part yourself means taking over everything the system did for it. It is worth it when one of these is true:

- the native part ignores the theme of the app or cannot be styled (the menus and combo boxes of most toolkits),
- the native part takes room the layout needs (a title bar above a top bar),
- the part has to do something the native one cannot, such as a list beside the menu whose rows can be removed.

Otherwise keep the native part. If you draw one menu, draw all of them. A native context menu beside an own drop-down list is the first thing that looks unfinished.

Stay native in any case for picking files and folders, printing, and the clipboard. People know these, and they carry system permissions and places the app does not know.

## Window frame and title bar

![The top bar of Shive is the title bar](images/title-bar-light.png)
![The same in dark](images/title-bar-dark.png)

One bar of 52 px does the work of two: it names the project, filters the board, searches, and is the handle of the window. A separate title bar would cost height and show the name twice.

**Order from left to right:** logo, project with its menu, areas as tabs with the number of open tasks, *+*, free space, search, minimize, maximize, close.

- **The empty parts move the window, a double-click maximizes it.** Always leave a free stretch, at the minimum width of the window as well. A bar full of controls cannot be grabbed.
- **The controls lie in front of the area that moves the window,** so it only gets what they leave over. The other way round, a click on a tab would drag the window.
- **Leave moving, resizing and snapping to the system.** Tell it "this is the title bar" instead of changing the position yourself. Then snapping to the edges, Win+arrow, Alt+F4 and several screens keep working.
- **Window buttons:** 46 px wide, as high as the bar, no rounding, no gap, the close button in the very corner, so that it can be hit without aiming. In a monochrome app they are monochrome too, the close button included. The middle one switches between *Maximize* and *Restore*.
- **Without a frame there is no edge and no shadow.** Draw a line of 1 px around the window and let the outer 5 px resize it. Drop both while it is maximized.
- **The tabs in the bar** are filters, not documents: one click selects, a click on the selected one shows everything again, a right-click renames or removes. The name is typed in the tab itself. When they do not fit, the strip scrolls and a button lists all of them.
- **A dialog dims the content but not the bar,** so the window can still be moved and closed.
- **On macOS** the buttons are on the left and belong to the system: keep them, and leave room for them. On the web there is no frame; the bar stays the same without the window buttons.

```slint
// Behind the controls, so it only gets what they leave.
WindowMoveArea {
    TouchArea { double-clicked => { root.toggle-maximized(); } }
}
HorizontalLayout { /* logo, project, areas, search, window buttons */ }
```

The window itself has `no-frame: true` and `resize-border-width: root.maximized ? 0px : 5px`. In Electron the same is `titleBarStyle: 'hidden'` with `-webkit-app-region: drag` on the bar and `no-drag` on every control in it; in Tauri `decorations: false` with `data-tauri-drag-region`.

## Menus and context menus

![Context menu of a card](images/card-menu-light.png)
![Project menu with the list beside it](images/project-menu-light.png)
![Context menu of a card in dark](images/card-menu-dark.png)

There is one menu component for everything: context menus, the project menu, drop-down lists. A new menu is only a list of rows, and all of them look and behave the same.

**Surface:** colour of a card, line of 1 px, radius 8 px, padding 5 px, 260 px wide. Rows are 28 px high with a radius of 5 px, a little less than the surface around them, so the two curves run parallel.

**Row, from left to right:** icon or coloured dot, text that takes the room, then a check mark, an arrow or a × at the right edge.

**Order in the context menu of an object:**

1. what is done most often – in Shive *Move to* with the four columns,
2. its properties, each as a section with a small muted heading and a check mark at the current value – *Priority*, *Area*,
3. what takes it away, below a line at the very end – *Archive*, *Delete task*.

- **Sections instead of submenus.** Moving a card takes one right-click and one click. If the menu gets longer than the window, it scrolls.
- **It opens at the pointer** and moves only as far as needed to stay inside the window. A menu of a button opens 4 px below it, aligned to its left edge.
- **The object keeps its look, and the selection does not change.** Whoever wants to move a card does not want to open it.
- **Everything in it exists somewhere else as well,** because nobody sees that there is a right-click: in the panel, by dragging, or by the menu key.
- **A menu for the empty space** beside the objects offers what concerns all of them, such as *Archive all*, and only while there are any.
- **The list beside the menu** starts level with the row that opens it. It opens and closes 250 ms late, so the pointer may cross other rows on its way.

```slint
MenuHeading { text: @tr("Move to"); }
for name[i] in root.columns: MenuItem {
    index: i;                       // its place for the arrow keys
    label: name;
    checked: i == root.column;
    chosen => { Actions.move(root.card.id, i); }
}
MenuSeparator { }
```

## Settings

![Settings, Personalization, with an open list](images/settings-light.png)
![The same in dark](images/settings-dark.png)
![Settings, Danger](images/settings-danger-light.png)
![Question before deleting a project](images/confirm-delete-light.png)

Settings are a dialog inside the window, 760 × 480 px, because they are needed rarely and the board should still be there afterwards.

- **Opened from the last row of the project menu** and by a button on the start screen. No gear in the top bar: it would take a place in view for something needed that rarely.
- **Tabs on the left,** 180 px, icon and name, the selected one with the usual selection. A line of 1 px separates them from the content.
- **One row per setting:** name on the left, control on the right, all controls 220 px wide. No description, because the names say enough.
- **Everything applies at once.** There is no *Save* or *OK*. Whoever chooses *Dark* sees it immediately and can go back in the same way.
- **The card keeps its size** when the tab changes, although one tab has two rows and the other a list. Tabs that make the dialog grow and shrink move everything the user was about to click.
- **What destroys data has a tab of its own at the end, in red.** Nobody gets there by accident. The rows show the project with its folder, so that two of the same name can be told apart.
- **The question lies above the settings,** so *Cancel* leads back to them. It says what is deleted and what stays, names the project, and *Confirm* can be pressed only after five seconds.

Before adding a row ask whether the app can decide by itself. Shive has two settings: language and theme.

## Select, tooltip, scroll bar

- **Select:** a field with the current value and a small arrow. It opens the same menu in its own width, with a check mark at the current value. The mouse wheel over a closed one does nothing; in many toolkits it changes the value unnoticed.
- **Tooltip:** colour of a card, line of 1 px, radius 4 px, as wide as its text. An explanation is at most 260 px wide and wraps. If the toolkit puts its own frame around it, get rid of that frame; two frames look like a bug.
- **Scroll bar:** thin, from the toolkit, but in the colours of the theme. Set the colour scheme of the toolkit along with your own theme, otherwise it stays light in the dark.

## What the toolkit gave for free

Go through this list for every part you draw. A missing point is usually noticed only by the people who depend on it.

- [ ] Keyboard: arrows, Home and End in long lists, Enter, Esc, Tab stays inside a dialog
- [ ] The menu key and Shift+F10 open the context menu of the focused object
- [ ] After closing, the focus is where it was. If a menu opens a dialog, close the menu first, or it takes the focus back
- [ ] Role, name and state for screen readers: menu item, checked, expanded
- [ ] A click beside it closes it, and a text being typed is saved first
- [ ] It stays inside the window at every edge, and scrolls when it is too tall
- [ ] Only one menu is open at a time
- [ ] Light, dark, and the change between them while it is open
- [ ] Scaling of 125, 150 and 200 %: lines stay sharp, text is not cut
- [ ] Frameless window: moving, double-click, resizing at all edges, snapping, minimize and restore, second screen
