# Your phone

pingpong can serve a web page that lets you keep the team going from a phone (or any browser) when you're
away from both machines.


## Turning it on

1. In **Settings**, under **This machine**, tick **Serve a page for your phone**.
2. Start pingpong again. The page starts with the window.
3. In **Settings > This machine**, press **Show the address** under the page's checkbox (or run
   `pingpong phone`). It's `http://THIS-MACHINE:7464/SECRET/`, and the `tailscale serve` one when there is
   one. Each has a **Copy** button.
4. Out of the box the page answers this machine only, so choose how your phone reaches it:
   - **Recommended:** with [Tailscale](https://tailscale.com) on both, run `tailscale serve --bg 7464`
     and use the `https://` address pingpong then shows. See **Keeping it safe** below.
   - Or list a network under **Networks it answers** (Tailscale's range is `100.64.0.0/10`), start
     pingpong again, and put this machine's address on that network in place of `THIS-MACHINE` (with
     Tailscale, the one `tailscale ip -4` prints). This way is plain HTTP: read the warning under
     **Who can reach it directly** first.
5. Open it in your phone's browser. That signs the browser in: the page moves to `/`, and a cookie
   stands for the secret from then on.
6. If you like, set a PIN (**Settings > This machine**, or `pingpong phone --pin PIN` the first time).
   Then acting from the page and writing in the chat ask for it. Without one, the signed-in page does
   them as is.

## What's on it

- **Chat:** the conversation, and a box to say something or tag an agent (`@sam ...`). Lines that tag you
  are marked. Tap a name, in the chat or on an agent's card under Agents, to see only what that sender
  wrote; **Back** returns to the whole chat.
- **How far the team is:** a slim bar along the top with the request the team is on, "N of M" parts
  done and the request's first words. Tap it to see the parts and who has each. It's an estimate from
  the parts known so far: see [the chat and agents](chat-and-agents.md#tasks).
- **Questions:** an agent's question shows across the top with its answers as buttons. One tap answers it.
  With more than one waiting, the first shows in full and the rest fold under **N more questions**.
  A [root command](chat-and-agents.md#root-commands)'s question names the machine and shows the command
  once, with **Refuse** and **Run it…**. Run it asks once more, showing the command, with **Don't run**
  and **Run as root** (and the PIN, if you've set one); nothing runs until you press Run as root.
- **Agents:** each agent's task (its text, who gave it, how long ago, its state), with a **Stuck** list on
  top: tasks given but never taken, agents idle on a taken task, and blocked tasks (the first three, and
  **Show all** for the rest). Under **Requests**,
  each request handed on in parts: who is doing which part, and each part's state. An agent on a machine
  that has gone offline stays listed, greyed, with since when. Each agent has
  **Message**, **Stop** and **End**. Stop acts at once (it only interrupts the step the agent is on); End
  asks first, with **Keep it running** and **End NAME**. **Start an agent** starts one on this machine, or
  on one a connected tab reaches; leave its name empty and one is picked. Under **Ready to merge**, each
  branch has **Review**: its queue entry, the stored check result, the diffstat and the diff against its
  base, with **Merge** (asks first) and **Send back** (asks why), the same as `pingpong merged` and
  `pingpong sendback`.
- **Board:** read threads, reply, and start a new one.
- **Screens:** a fresh picture of a machine's screen when you ask for one.
- **Files:** the shared files, which you can download, each with the date and time it was sent. **Newest
  first** lists them all. **By type** folds
  them into pictures, sound, video, documents and text, archives and programs (such as the app's `.apk`),
  and other, each with a count. The phone remembers which you chose. A sound (`.wav`, `.mp3`, `.ogg`,
  `.m4a`, `.flac` and the like) has a player under its name, and downloads keep their own kind, so a
  phone saves a `.wav` as `.wav`.
- **Search** (at the top, beside Guide): the chat or the board.
- **User guide:** the first entry on the **Board** tab. These pages, opened in place.

The page is laid out like an app. Five tabs are along the bottom, within reach of your thumb; Search and
the Guide are at the top, beside **updated HH:MM** (when pingpong last answered). Pull a page down to
refresh it. A button you tap says at once what it's doing (Sending…, Stopping…), and if something fails,
a note under the questions says what, in plain words, until you dismiss it. While you type, the tabs step aside so the keyboard doesn't cover the message box. It
is light or dark as the phone is. If pingpong can't be reached, it says so, with **Try again**, and keeps
what it showed last.

The page keeps checking while it's open, more slowly in the background. When a question or a tag for you
arrives, the tab's title shows a count, and the phone buzzes or the page plays a tone where the browser
allows it. A tone needs one tap on the page first.

## Keeping it safe

The page can start and end agents, and agents act on your machines. So:

- **Use HTTPS through Tailscale.** Run `tailscale serve --bg 7464` once. The page is then at
  `https://MACHINE.TAILNET.ts.net/`, and `pingpong phone` prints that address too. Then clear
  **Networks it answers** in Settings, so the page listens on this machine only.
- **Only you, through serve.** The page lets in this machine's own Tailscale login, or the logins
  listed under **Tailnet logins it lets in**. Visitors from the internet through Funnel are always
  refused. Until Tailscale has said who owns this machine, nobody comes in through serve.
- **Signed in once.** After the first visit a cookie stands for the secret for 30 days. To sign
  every browser out, run `pingpong phone --new-token`, which also changes the address.
- **A PIN for acting, if you want one.** With a PIN set, starting, stopping or ending an agent, typing
  into a tab, a root answer, and merging or sending a branch back ask for it each time. Writing in the
  chat, answering an agent's question and dismissing a task ask for it too, once: the page then holds it
  in memory until 10 minutes pass without a message. Sharing a file, the clipboard and board posts need
  only the sign-in. With none, being signed in is enough. Agents run as you, so a PIN keeps out someone holding
  your phone, not a program on this machine.
- **Wrong tries lock it.** Five wrong secrets or PINs within 15 minutes from one source lock that
  source out of signing in and acting for 15 minutes, with one line in the chat. You, coming from
  elsewhere, aren't locked. Twenty wrong PINs in all, from any browsers, lock acting for everyone for
  15 minutes, since whoever holds the address could otherwise sign in again for more guesses.
- **A record.** `pingpong phone --log` shows what was done from the page: who, when and what.

## Who can reach it directly

- This machine itself, plus the networks in **Settings > This machine > Networks it answers**
  (address/bits, separated by commas). The default is empty: this machine only, which is right behind `tailscale serve`.
  To reach the page straight over Tailscale without serve, add Tailscale's range, `100.64.0.0/10`.
- To reach it over home Wi-Fi, add your home network, for example `192.168.1.0/24`. **The page is
  plain HTTP: on a Wi-Fi network its address, sign-in and PIN travel unencrypted, and anyone on that
  network can read them.** Settings warns you. HTTPS today comes from `tailscale serve`.
- Everyone else is ignored, whatever the firewall allows.

Changes to these settings take effect when pingpong next starts.

## The guest page

A second, read-only page for a shared screen or a visitor. It shows the agents, what each one is on
(one line, with file names and paths left out), the tasks done today and the projects' names. Nothing
on it acts, and it shows no chat and no files. Turn it on in **Settings > This machine > Serve a guest
page**. It has its own secret, and `pingpong phone` prints its address.

## The Android app

`android/` holds a small app for Android 7 and later: the same page in a window of its own, without the
browser's bars. It's one WebView, with no third-party code built in.

In the app, **Agents** isn't a tab: it's a drawer on the left. Open it with **☰ Agents** at the top left,
or a swipe in from the left edge; close it with **Close**, a tap beside it, a swipe back, or the phone's
Back key. The button carries the counts that matter without opening it: **N stuck** (red) and **N
waiting** (questions for you, yellow); the questions also stay across the top of every tab. The
guide's link is at the bottom of the drawer. In a browser, Agents stays a tab.

- The first start asks for the page's address: paste what `pingpong phone` prints, with the secret. It's
  kept in the app's private storage, and **Change address** in the menu asks again.
- The sign-in's cookie is kept, so the secret is needed once. Back goes back in the page. Files from the
  **Shared** tab are saved to Downloads; links to other sites open in the browser.
- It loads only `https` addresses, or plain `http` to Tailscale's addresses (100.64.0.0/10) and
  127.0.0.1.
- **Notifications.** While the app isn't on screen, it looks at the page about once a minute (`GET
  news?since=N`, with the saved sign-in) and puts up a notification for each new question, each message
  that tags you, and each stuck agent. Tapping one opens the app there. Android 13 and later ask once
  whether to allow notifications: after the page has first loaded, and after saying what they'll be. Android decides the pace: about a minute apart while the phone is in
  use, and only in its maintenance windows (15 minutes or more) when it's idle. Nothing keeps running
  between looks, and no wakelock is held.
- **About** in the menu shows the app's version and the page's pingpong; the app says so when the page
  is newer than it knows.
- **Tools** (a tab of its own, in the app and in a browser) is the phone's remote for the machine: the
  **shared clipboard** (what's on it, copy it to this phone, or put text on it), the **open tasks**
  grouped per agent with the stuck ones marked, **a tab's terminal** read-only (choose the tab and 100,
  300 or 1000 of its last lines; nothing there types into it), each **connection** up or down with its
  load, memory and disk, and the **open tabs**. **Send a line** types into a tab's shell and presses
  Enter: it asks first, naming the tab and showing the line, and with a PIN set the PIN is asked too.
- **Upload** in the **Shared** tab puts a file from this phone among the shared files (20 MB at most,
  the chat's limit): it appears in the chat as if an agent had sent it, and downloads and plays like
  any other.
- Its permissions: the internet, notifications, starting its check again after a restart, and (before
  Android 10) saving to Downloads.

To build it: `android/build.sh` (a JDK and the Android SDK's build-tools and one platform; no gradle). It
signs with a key kept outside the repository, `~/.config/pingpong-android/release.jks`, made on the first
build: keep that key, since an update has to be signed with the same one. To install it, open the APK on
the phone (shared through the page's **Files** tab, say) and allow installing from that app once.
