---
title: Put a password on your books
description: "Keep your books in a Mac file that needs a password, step by step: make the file in Disk Utility, copy your books in, check the copy, and deal with the old one. With shorter notes for Windows and Linux."
order: 6
tags: []
---

# Put a password on your books

Your books are ordinary files, so anyone who can open the folder can read them. On a Mac, you can keep them in one file that needs a password. This page calls it the protected file. Ledgeline asks for the password when it opens your books, and locks them again when you quit.

> [!WARNING]
> **If you forget the password, your books are gone.** Nobody can reset it. We can't, and neither can Apple. Before you start, write the password on paper and keep it somewhere safe, away from the Mac.

You make the protected file once, with Disk Utility, a program that comes with every Mac. There are four parts, in this order:

1. [Make the protected file](#make-the-protected-file)
2. [Copy your books in](#copy-your-books-in)
3. [Check the copy](#check-the-copy)
4. A few weeks later, [deal with the original](#deal-with-the-original)

Your old books stay where they are until you delete them yourself in the last part.

Already have a protected file? Go to [every day](#every-day), [a file that is nearly full](#if-the-file-is-nearly-full), [a file that is read-only](#if-the-file-is-read-only) or [a forgotten password](#if-you-forget-the-password). For other computers, see [Windows](#windows) and [Linux](#linux).

## Do you need this?

If your only worry is a lost or stolen Mac, turn on FileVault instead. It's in **System Settings → Privacy & Security → FileVault**. Whoever ends up with the Mac then can't read anything on it without your login password.

A protected file also covers:

- copies of it in iCloud Drive or Dropbox, on a USB stick or on a backup disk
- someone else using your Mac while your books are locked

It doesn't cover:

- your books while they are open
- files you save somewhere else, such as Excel exports, PDFs and bank downloads
- older copies of your books, including those in Time Machine

[What stays outside the protected file](#what-stays-outside-the-protected-file) has the details. You can't open protected books on an iPhone or iPad.

## Make the protected file

These steps are for macOS 26 or later. To see which macOS you have, choose **Apple menu → About This Mac**. For macOS 14 or 15, first read [On an older Mac](#on-an-older-mac).

1. Quit Ledgeline. If you use Ledgeline Invoicer or Ledgeline Reporter, quit those too.
2. Press <kbd>Cmd</kbd>+<kbd>Space</kbd>, type *Disk Utility* and press <kbd>Return</kbd>. Disk Utility opens.
3. In the menu bar at the top of the screen, choose **File → New Image → Blank Image**. Don't choose **Image from Folder**. It leaves little room for new transactions. A window opens with a form to fill in.
4. In **Save As**, type *My Books*, or anything you want. This is the name of the file.
5. In **Where**, choose **Documents**, or any folder you like.
6. In **Name**, type the same name again. This is the name you'll see in Finder while your books are unlocked.
7. In **Image Format**, near the bottom, choose **Apple Sparse Image (ASIF)**. Do this before you set the size, because changing it can put the size back to 100 MB.
8. In **Size**, type *1 GB*. This is the most the file can ever hold. It takes up only the space your books need, so there's no harm in a generous size. If your books folder is bigger than 300 MB, make the size five to ten times larger than you need so you have room to grow.
9. In **Format**, choose **APFS**.
10. In **Encryption**, choose **256-bit AES encryption**. This is what adds the password.
11. Leave **Partitions** as it is.
12. Look over the form once more. **Size** should say 1 GB or the size you typed, **Encryption** should say 256-bit, and **Image Format** should say Apple Sparse Image.
13. Click **Save**. Disk Utility asks for a password.
14. Type your password twice. Four unrelated words make a good password: hard to guess, and easy to type. If you see **Remember password in my keychain**, make sure it is *not* ticked. If it's ticked, anyone using your Mac while you're logged in can open the file without the password.
15. Click the button to confirm. When Disk Utility has finished, click **Done**.
16. Quit Disk Utility.

You now have two things called *My Books*, or whatever you named the image:

- **The disk** is where your books go. Look for it in the list at the left of a Finder window, under **Locations**. It's there only while the file is unlocked.
- **The file** is in the folder you chose. It's what you open in Ledgeline, and what you back up.

The rest of this page calls them *My Books*.

## Copy your books in

If you don't have any books yet, go to [Starting new books](#starting-new-books).

If you already have books, first find the folder they're in. If you made them with Ledgeline's **New** wizard, it's the folder you chose there. If you don't remember:

1. Open Ledgeline and hold the pointer still over the name of your books, at the top right. A small label appears. It starts with the name of the file, such as `main.journal`. Ignore the rest of it.
2. Quit Ledgeline.
3. Open a Finder window, press <kbd>Cmd</kbd>+<kbd>F</kbd> and type that name.
4. In the menu bar, choose **View → Show Path Bar**. Click the file in the results. The bar at the bottom of the window shows the folder it's in.

Then copy the folder:

1. Drag the whole folder onto the *My Books* disk in Finder's list. Drag the folder itself, not the files inside it, because some of the files are hidden and would be left behind.
2. Wait for the copy to finish.
3. Click the *My Books* disk and check that your folder is there.

This makes a copy. Your original folder hasn't changed.

> [!NOTE]
> Some books read files that are kept outside their own folder. If yours do, **Settings → Journal** in Ledgeline says so, with "outside this folder" and the names. Those files don't come along when you copy the folder. If a name starts with `../`, copy the folder one level up, the one that holds both. Otherwise the files stay where they are, with no password.

### Starting new books

You can make them inside the protected file from the start, so there's nothing to copy or clean up later:

1. Open Ledgeline and choose **File → New…**.
2. In the **Folder** step, click **Choose folder or protected file…**. Go to the folder where you saved the *My Books* file, choose it and click **Open**.
3. If Ledgeline says "**My Books** is locked", type your password and click **Unlock**. You're back in the wizard, and everything you filled in is still there.
4. Finish the wizard. A small open padlock beside the name of your books, at the top right, means they are in the protected file.
5. Quit Ledgeline. In a few seconds, the *My Books* disk disappears from Finder. If it's still there, click the eject button (⏏) beside it.
6. Open Ledgeline again. It asks for the password. Read it from your piece of paper and type it, so you know that what you wrote down is right.

This works the same when you start from another app's export, such as Quicken's.

The books go right in the protected file. If you'd rather have them in a folder of their own there, type a name for it in the wizard. You have to when there is something in the file already.

That's all. Go to [Every day](#every-day).

## Check the copy

Do this before you touch the original.

1. **In Finder's list, click the eject button (⏏) beside *My Books*. The disk disappears. Your books are now locked. Don't skip this step, or Ledgeline finds the file already unlocked and doesn't ask for the password.**
2. Open Ledgeline. It opens your old books, the ones without a password.
3. Go to **Reports**, choose **Balance Sheet** and write down **Total Assets**, near the bottom.
4. Go to **Journal** and write down the newest two or three transactions.
5. Choose **File → Open journal…**, go to the folder where you saved the *My Books* file, choose it and click **Open**.
6. Ledgeline says "**My Books** is locked". Type your password and click **Unlock**.
7. If Ledgeline asks "Which file is the main one?", choose the main file of your books, usually `main.journal`, and click **Open**. It remembers your answer.
8. Look for a small open padlock beside the name of your books, at the top right. It means you are looking at the protected books.
9. Compare **Total Assets** and the newest transactions with what you wrote down. They should be the same.
10. Quit Ledgeline. In a few seconds, the *My Books* disk disappears from Finder.
11. Open Ledgeline once more. It asks for the password straight away. Read the password from your piece of paper and type it. Now you know that what you wrote down is right.

If something doesn't match, stop and keep using your old books. Nothing in them has changed. You can delete the protected file and start again.

A few choices don't move with the books, because Ledgeline keeps them by the folder the books are in. Set these again if you use them: the [exchange rates](holdings/prices.md#exchange-rates) you ticked, the [default projection](projections/index.md#your-default-scenario), the permission for a [fetcher](imports/fetcher.md#allowing-a-fetcher-on-each-device) to run, and the books the Invoicer's [menu bar timer](time/menu-bar-timer.md) uses.

## Deal with the original

Use the protected books for a few weeks. Until you delete the original, it stays in **File → Open Recent**, and it's easy to open the wrong one. In that menu, the protected one says **(protected)** after its name. The one with the padlock is always the right one to work in.

When you're sure, clear out the old copies:

1. If you saved reports in the [assistant](assistant/results.md#saved-reports), open your old books and delete those reports from its **Saved reports** list. They can hold account names. Save them again later in the protected books.
2. Move the old folder to the Trash. Then choose **Finder → Empty Trash**.
3. If the old folder was in iCloud Drive, go to [icloud.com/iclouddrive](https://www.icloud.com/iclouddrive), choose **Recently Deleted** and delete it there too. iCloud Drive holds the Documents folder as well on many Macs. Dropbox and other services have their own page for deleted files.
4. Quit Ledgeline Invoicer and Ledgeline Reporter if they're running, and open your protected books in Ledgeline.
5. Go to **Settings → Books**, click **Erase leftover copies…**, read what it says, and click **Erase**. This removes parts of your old books that Ledgeline kept in its own folders. Afterwards you can't undo changes the assistant made before the move. It does this for all your unprotected books. See [Leftover copies](settings/settings-files.md#leftover-copies).
6. Delete old bank statements and Quicken files from your Downloads folder.

**Time Machine** may still have the old folder. It deletes its oldest backups only when the backup disk is full, which can take years. To protect those copies, put a password on the backup disk itself. Apple explains how in [Keep your Time Machine backup disk secure](https://support.apple.com/guide/mac-help/keep-your-time-machine-backup-disk-secure-mh21241/mac).

## Every day

**Open Ledgeline, type the password, work, and quit.** Quitting locks your books.

**To lock without quitting,** choose **File → Lock Books**, press <kbd>Ctrl</kbd>+<kbd>Cmd</kbd>+<kbd>L</kbd>, or click the padlock. Do this before someone else uses your Mac. If something isn't saved yet, or a file you dropped on **Imports** isn't imported yet, Ledgeline asks you about it first.

**Your books stay unlocked while Ledgeline is open,** even when the Mac sleeps or you walk away. Quit or lock when you're done.

**If your books can't be locked,** another program is still using a file in them. Ledgeline names it, for example "Microsoft Excel still has march.xlsx open." Close that file and click **Try again**. **Leave unlocked** goes back to your books. If you quit Ledgeline while the file is still open, look in Finder. If the *My Books* disk is still there after half a minute, close the file and click the eject button.

**If Ledgeline asks you to eject the disk in Finder instead,** it can't find the *My Books* file any more, perhaps because the file was renamed or moved. Your books are still unlocked. Click the eject button beside the *My Books* disk to lock them.

**If Ledgeline says it couldn't check whether your books are in a protected file,** it hasn't opened them. It says so instead of opening them without the padlock. Try again. If it keeps happening, restart the Mac.

**If Ledgeline says your books are in use,** another program is using the *My Books* file, such as a cloud drive or a backup that is copying it. Wait a moment and click **Try again**. If you unlocked the file in Finder and then renamed or moved it, eject the *My Books* disk in Finder first.

**Always open the file from Ledgeline,** not by double-clicking it in Finder. If you unlock it in Finder, Ledgeline uses it without asking for the password, and leaves it unlocked when you quit. To lock it then, choose **File → Lock Books** or click the eject button in Finder.

### With Invoicer and Reporter

All three apps open protected books. Choose the same *My Books* file, in Reporter too, even though its menu says "Folder":

| App                | Menu                      |
| ------------------ | ------------------------- |
| Ledgeline          | **File → Open journal…**  |
| Ledgeline Invoicer | **File → Open Books…**    |
| Ledgeline Reporter | **File → Open Folder…**   |

While your books are unlocked in one app, the others open them without asking for the password. If one of them is asking for it already, click its window and your books open. The books are locked when you quit the last one.

**Lock Books** doesn't work while another of the three has the same books open. It says, for example, "Ledgeline Invoicer still has these books open." Quit that app and click **Try again**.

The Invoicer's menu bar timer can't record time while your books are locked.

## Cloud drives and backups

You can keep the protected file in iCloud Drive or Dropbox. The copy there is locked too.

- **Use one Mac at a time.** Quit Ledgeline on the first Mac and wait for the upload to finish before you open your books on the second. If both change them, you end up with two versions, and Ledgeline can't combine them.
- **Each Mac needs macOS 26 or later** to open an `.asif` file. We haven't tried older ones. If one of your Macs is older, make the kind of file described in [On an older Mac](#on-an-older-mac).
- **iCloud Drive uploads the whole file again after a change,** not only the part that changed. An `.asif` file takes only the space your books need, so for most people that's quick.
- **Keep a second copy.** Now and then, quit Ledgeline and copy the *My Books* file to a USB stick. The copy opens with the same password.

## If the file is nearly full

Ledgeline tells you when little room is left. If there's no room to save something, it says "There's no room left in this protected file, so nothing was saved. Your change is still here."

Move your books to a bigger file:

1. Make a new protected file, following [Make the protected file](#make-the-protected-file). Call it *My Books 2* and give it a bigger size.
2. Unlock the old file by double-clicking it in Finder. Type the password, and leave **Remember password in my keychain** unticked.
3. Drag your books folder from the *My Books* disk to the *My Books 2* disk.
4. If you use the assistant, bring its saved reports and undo history too. Open the *My Books* disk and press <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd> to show hidden files. Drag the folder called `.ledgeline-private` to the *My Books 2* disk. Press the same keys to hide such files again.
5. Eject both disks.
6. Check the new file as in [Check the copy](#check-the-copy), then delete the old one.

## If the file is read-only

Ledgeline says "This file was made read-only, so you can look but not change anything." The file was made with a kind that can't be changed later, or it's on a disk you can't save to. Move your books to a new file with the steps [above](#if-the-file-is-nearly-full).

## If you forget the password

Nobody can reset it, and there is no other way in.

- Check Caps Lock and try passwords you've used before.
- Look for the piece of paper, and in the **Passwords** app if you save passwords there.
- Time Machine or another backup may have your old books folder, from before you made the protected file.

## To change or remove the password

**To change it,** make a new protected file with the new password and move your books to it, with the steps in [If the file is nearly full](#if-the-file-is-nearly-full). Copies of the old file still open with the old password, so delete those too.

**To stop using a password,** unlock the file, drag your books folder from the *My Books* disk back to Documents, eject the disk, and open the folder's main file with **File → Open journal…**.

## What stays outside the protected file

While protected books are open on a Mac, the three apps keep what they write about them inside the protected file, in a hidden folder called `.ledgeline-private`. That covers the assistant's undo history and saved reports, the report you chose for the Custom tab, what bank sync remembers and downloads, statements waiting to be imported, and PDFs of draft invoices. A reconciliation you haven't finished is saved next to your journal, so it is inside too. They are locked with your books.

These stay outside, where someone using your Mac could see them:

- **Names, but no transactions or amounts.** The apps remember which files you opened, which file is the main one, and the last report you looked at in Reporter. The Invoicer remembers who last stopped a timer, and when. Your settings can name currencies you use and some accounts, such as ones you pinned in Reporter's quick log.
- **Files you save or export** to Downloads, the Desktop or anywhere else outside the *My Books* disk, and copies other programs make when you open your files in them.
- **Keys for bank sync and the assistant.** They are in your Mac's keychain, as for any other books. They don't open your books.

## On an older Mac

macOS 14 and 15 can't make an `.asif` file. Make a `.dmg` file instead. Ledgeline opens it the same way. Follow [Make the protected file](#make-the-protected-file) with two changes:

- **In step 7,** choose **read/write disk image**. Don't choose **sparse disk image**, which makes a `.sparseimage` file. That kind is slow with a password, and newer versions of Disk Utility no longer make it.
- **In step 8,** type *200 MB*, or three times the size of your books folder if that's more. This kind of file can take up its full size, on your Mac and in iCloud Drive, so don't make it much bigger than you need.

Everything else on this page is the same, except that the file's name ends in `.dmg`.

If you already have a protected `.dmg`, `.sparsebundle` or `.sparseimage` file, on any Mac, you can keep using it. Ledgeline opens all three.

## Windows

Ledgeline can't unlock or lock books on Windows. Another program does that, and Ledgeline opens the books like any others while they're unlocked. Two free programs that do this:

- **[Cryptomator](https://cryptomator.org/downloads/)** suits books in OneDrive or Dropbox. Choose **Create New Vault…**, pick a name, a place and a password, and keep the recovery key it offers. Click **Unlock**, then **Reveal Drive**, and copy your books folder there. **Lock** locks it again.
- **[VeraCrypt](https://veracrypt.io/en/Downloads.html)** makes one protected file. Click **Create Volume** and accept the first choice on the first two pages. Then choose a file name, a size and a password. To unlock it, pick a drive letter, click **Select File**, choose the file and click **Mount**. **Unmount** locks it again. Use the same letter every time. Installing it needs an administrator.

With either one:

1. Unlock it before you open your books. If you forget, Ledgeline says "These books may be in a locked drive. Unlock it, then try again."
2. Open the copy, and compare it with the original as in [Check the copy](#check-the-copy), before you delete the original.
3. Quit all the Ledgeline apps before you lock it.

We haven't tested Ledgeline with these programs ourselves, so don't skip step 2.

On Windows, Ledgeline keeps some of what it writes about your books in its own folders in your Windows profile, not in the locked drive. That includes the assistant's undo history and saved reports, and what bank sync remembers and downloads. To protect those as well, turn on device encryption or BitLocker, which cover the whole PC, as FileVault does on a Mac.

## Linux

As on Windows, unlock your books with another program first, then open them in Ledgeline. Quit Ledgeline before you lock them. [gocryptfs](https://nuetzlich.net/gocryptfs/) keeps an encrypted folder, which works well with sync tools:

```sh
mkdir ~/books.enc ~/books
gocryptfs -init ~/books.enc     # once: asks for a new password
gocryptfs ~/books.enc ~/books   # unlock
fusermount -u ~/books           # lock
```

`gocryptfs -init` also prints a master key. Write it down, because it can open your books if you lose the password.

If your books are on an encrypted drive that your desktop unlocks for you, that works too.

The apps keep some of what they write about your books in their own folders in your home folder, not in the encrypted one, as described for Windows above. Encrypting your whole disk covers those.
