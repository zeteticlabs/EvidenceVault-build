# Installing Evidence Vault on Windows

For Windows 10 or Windows 11 (64-bit). You do not need to be an administrator.

## 1. Install the app

1. Double-click the file `Evidence Vault_..._x64-setup.exe`.
2. Windows may show a blue box that says **"Windows protected your PC"** (this is Microsoft
   Defender SmartScreen). It appears because the app is new and not yet signed with a paid
   certificate. It is expected, and the only button you see at first is **Don't run**: do not
   press it.
   - Click **More info** (the small underlined words under the message).
   - A **Run anyway** button appears at the bottom. Click it.
3. In the installer, click **Next**, then **Install**, then **Finish** (leave "Run Evidence
   Vault" ticked to open it now). You can find it later in the Start menu under
   **Evidence Vault**.

### If Windows says "Smart App Control blocked an app"

Some new Windows 11 laptops have **Smart App Control** turned on. It is stricter than the blue
box above: it can block an app that is new and not signed, and there is **no Run anyway**
button. The message says **"Smart App Control blocked an app that may be unsafe"** or **"Part
of this app has been blocked"**. It can appear when you open the installer, when you open the
app, or later, when the app starts its AI helper for the overnight review.

What it means: Windows does not know this app yet. It does not mean something is wrong with
your files. Nothing was installed or changed, and any case you already made is safe and still
locked.

What to do: **don't try to get around it yourself.** Tell the person who gave you this app,
and say the words on the message (a photo of the screen with your phone is fine). They can
send you a version Windows accepts or help you decide on the next step. Turning Smart App
Control off makes your PC less protected, so only do that with someone you trust helping you.

If the computer has no Microsoft Edge WebView2 (almost every Windows 10 and 11 PC already has
it), the installer adds it. This needs the internet once.

## 2. Make a backup of your iPhone on this PC

1. Install **Apple Devices** from the Microsoft Store (free). iTunes also works.
2. Connect your iPhone with a cable and unlock it. If the iPhone asks **"Trust This Computer?"**,
   tap **Trust** and enter your passcode.
3. In Apple Devices, click your iPhone, then **General**. (In iTunes: click the phone icon, then
   **Summary**.)
4. Choose **"Back up all of the data on your iPhone to this computer"**.
5. Tick **"Encrypt local backup"** and choose a backup password. Write it down: nobody can
   recover it, not Apple and not this app.
6. Click **Back Up Now** and wait until it finishes. The backup needs about as much free space
   on this PC as your iPhone uses (on the iPhone: **Settings > General > iPhone Storage**), and
   it can take 30 minutes to 2 hours. Keep the iPhone connected until it says it is done.

Forgot the backup password? Nobody can recover it, but you can remove it: on the iPhone open
**Settings > General > Transfer or Reset iPhone > Reset > Reset All Settings**. Your messages
and photos are not deleted (settings like Wi-Fi networks go back to their defaults). Then make
a new encrypted backup with a password you write down.

Evidence Vault finds the backup by itself. If you open **Bring in messages** before the backup
is finished, leave the app open: it looks again every few seconds and when you come back to its
window, and there is a **Look for my backup again** button. Windows keeps the backup in one of
these folders:

- `C:\Users\<your name>\Apple\MobileSync\Backup` (Apple Devices, or iTunes from the Microsoft Store)
- `C:\Users\<your name>\AppData\Roaming\Apple Computer\MobileSync\Backup` (iTunes from Apple's website)

## 3. WhatsApp

- If WhatsApp is on the iPhone, its chats are inside the backup. In **Bring in messages** they
  are listed next to the Messages conversations, with a green **WhatsApp** label.
- If you only have a chat WhatsApp exported (in WhatsApp: open the chat, tap the name at the
  top, **Export Chat**, **Attach Media**, then save or email the file and copy it to this PC),
  click **Add a WhatsApp chat export…** and choose the `.zip` or `.txt` file. The app asks which
  name is yours, which time zone the phone was in, and, when the dates could be read two ways,
  which way is right. An exported chat is weaker evidence than a backup (the file can be
  edited), and its exhibits say so.

## 4. Recorded conversations

> This part describes the recordings update. If step 1 in your app is still called **Bring in
> messages** (not **Bring in your messages and recordings**), your version does not have it
> yet; the rest of this guide is the same.

If you recorded talks, for example with **Voice Memos** on your iPhone, there are two ways to
bring them into your case. Both are in step 1, **Bring in your messages and recordings**, on
the **Recordings of conversations** card.

1. **From your phone backup.** When you open your iPhone backup in step 1, the app also looks
   for Voice Memos in it and lists them (title, date and time, length). They come in together
   with the messages you choose.
2. **Add recording files.** Click **Add recording files** and choose the files, or **Choose a
   folder**. It takes `.m4a .mp3 .wav .aac .caf .aiff .flac .opus .ogg` files. When a file
   has no saved recording time, the app uses the file's date on this PC and asks you to check
   it; you can type the right time, and the original stays on record.

**Not in the backup?** Voice Memos kept in iCloud are often not inside the phone backup. Then
the app says so, and you can get them from the iPhone yourself: open **Voice Memos**, choose a
recording, tap **Share**, then **Save to Files** (or email it to yourself), copy it to this PC
and use **Add recording files**. If the app found the Voice Memos list in the backup but could
not read it, it says so on the same card; the other way in still works.

The files are copied into your locked case byte for byte, with their fingerprint (SHA-256);
the originals on this PC are never changed. The app then listens to each recording on this PC,
writes what was said, and tells the voices apart. It asks you **Who is speaking?** once per
recording: play each voice and choose Me, the other person, someone else, or not sure. If the
other person is not listed (no texts from them in the case yet), choose **A person in the
case...** and type their name once; after that they are a choice on every recording. Added
the wrong name? Press **Undo** right away; to fix the spelling later, press **Fix the name**. The
transcript and speaker labels are made by a machine, so check them against the audio.

When the files for listening are not on this PC yet, the recording's page offers **Download
the speech files** right there (once, about 0.7 GB), then listens.

**Before you use a recording:** some states require everyone in a conversation to agree to
being recorded. Ask a lawyer or legal aid office before you use or share a recording. (This is
not legal advice; the app shows the same note when you add recordings and when you put one in
an exhibit. If you say you are not one of the voices, it shows a stronger note on that
recording.)

**In an exhibit**, a recording is printed as "Recorded conversation" and its audio file gets a
plain number (`R-1`, `R-2`, …) unless you tick **Print the recordings' titles and file names**,
because a title like "Kitchen" can say more than you mean to. The custody record keeps the
original title and file name either way. Voices you have not named and times you have not
checked are listed as warnings before you make the exhibit.

## 5. Preparing your case overnight

Step 3 in the app, **Prepare my case overnight**, reads through your whole case on this PC
while you sleep and writes you a review to read in the morning: answers to 8 common questions,
notes for each month, messages worth a look (from both of you), and what your voice notes
say. Nothing leaves this PC. It is an AI draft, not legal advice, and every line points to the
message it came from so you can check it.

How long it takes, on a laptop like an Intel Core i7 with 16 GB of memory and no graphics card
(measured numbers are in `docs/OVERNIGHT.md`, section 8):

- **The first time only:** the app downloads the AI helper files (about 5.2 GB, plus 0.7 GB
  for voice notes and recordings: 671 MB to listen and 36 MB to tell voices apart). That
  takes about 10 to 45 minutes, depending on your internet. Stay until
  the download finishes if you can; after that you can go to bed. Then it spends about 2 minutes
  checking this PC's speed.
- **A small case** (a few thousand messages): about **3 to 5 hours**, one night.
- **A typical case** (about 10,000 messages over a year and a half, 40 voice notes): about
  **6 to 8½ hours**. That is one night if you start in the evening. The screen shows the range
  for your own case before you start, and it gets more exact after the speed check.
- **A big case** (more than about 11,000 messages) can take **two nights** on a laptop like this.
- **Recordings** (with the recordings update) add about **23 to 32 minutes for each hour of
  recordings** on a laptop like this (about 21 seconds per minute of audio, measured on the
  Windows test machines, plus a margin): listening and telling the voices apart. The 36 MB for
  telling voices apart comes down with the voice-note files. The card's estimate includes your
  recordings, and the morning review says how many recordings it listened to and which ones
  still need you to say **Who is speaking?**.

When it needs more than one night, the card says so at the top ("This takes about two nights
on this computer") and gives you a plan:

1. **Tonight:** plug in the laptop, keep the lid open and press **Start tonight**.
2. **Tomorrow morning:** if you need the laptop, press **Pause** and use it. Everything it
   finished is kept. It reads your newest months first, so you can already read what it has
   so far.
3. **Tomorrow night:** plug in again, keep the lid open and press **Continue**. It carries on
   where it stopped and never does finished parts again.

Before you start:

1. Plug the laptop in. Check there is room on drive C: (the first time, about 8 GB free for the
   AI helper files). If there is not enough room, the start button stays off and the card says
   how much space to free up; press **Check again** after you empty the Recycle Bin or delete
   big files you don't need.
2. Close your web browser and other apps (the AI helper needs about 6.5 GB of memory).
3. Keep the lid **open**. Many newer laptops go to sleep when the lid closes, even while the app
   asks them to stay awake. The app keeps the screen on and can dim its own window for the
   night.
4. If Windows says it needs to restart for an update, restart **before** you start, then open
   your case again. To stop updates from restarting the PC overnight, open **Settings >
   Windows Update** and click **Pause updates** (for example for 1 week).
5. Don't close the app's window; you can minimise it. If you press X while it works, the app
   asks first.

While it runs, your case stays open. If anyone else can get to this laptop, press
**Windows key + L** to lock the screen; the review keeps going. The case locks itself when the
review finishes.

If the night is interrupted (the battery runs low, the PC restarts, Wi-Fi drops), everything
it finished is kept. Open your case and press **Continue**; a Wi-Fi drop during the download is
retried by itself for about 40 minutes.

## 6. Good to know

- Your case stays on this computer. The app only goes online to download the AI helper files
  (for the overnight review or the optional assistant), and then only to fetch those files.
- Keep the case in a folder that does not sync to OneDrive (on many new PCs, Documents and
  Desktop do). For example, make `C:\Users\<your name>\Evidence Vault cases`. The app warns you
  when the folder you choose syncs.
- The same goes for exhibits and for a saved copy of your morning review: these files are not
  locked with your passphrase, so anything put in a OneDrive folder is copied to the internet
  (and anyone who can sign in to that Microsoft account could see it). The app warns you and
  offers **Choose another folder**; a folder like `C:\Users\<your name>\Evidence Vault exhibits`
  stays on this PC.
- The optional assistant needs at least 16 GB of memory and a processor from about 2015 or
  later (it needs AVX2; budget Celeron and Pentium Silver chips do not have it). On Windows it
  runs on the processor, so each answer can take a minute or two.
- To hide your case at once, press **Ctrl+Shift+L**, or click **Lock now** at the bottom left
  of the window (it is always there, even on a small screen). Shortcuts use **Ctrl**.
- When you make an exhibit, the names of your tags (including the ones from **Keep this** in
  your morning review) are **not** printed on it unless you tick **Print tag names next to each
  message**. Ask your lawyer before you do: the court and the other side would read them.
- Photos taken in the iPhone's HEIC format are shown in exhibits when Windows can read HEIC
  (most Windows 11 PCs can). If yours cannot, install the free **HEIF Image Extensions** and
  **HEVC Video Extensions** from the Microsoft Store and bring the messages in again; until then
  exhibits list those photos by file name and fingerprint (SHA-256). The original files are
  always kept unchanged.

## Removing the app

Open **Settings > Apps > Installed apps**, find **Evidence Vault**, click the three dots, then
**Uninstall**. Your case folders are not deleted; delete them yourself if you want them gone.
