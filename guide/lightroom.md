# Round-trip through Lightroom Classic

Use the Antitone plug-in to edit camera RAW originals and bring finished TIFFs back
into the Lightroom catalog. Lightroom's Develop edits are not transferred to Antitone.

## 1. Install the plug-in

[Install Antitone](../README.md#download) and download the ZIP named
`Antitone-Lightroom` with the version suffix from the
[same release](https://github.com/emil-e/antitone/releases). Keep the extracted
`Antitone.lrplugin` folder somewhere permanent. The plug-in is available for macOS
and Windows; launching it from Lightroom on Windows has not been verified.

1. In Lightroom, choose **File → Plug-in Manager → Add** and select
   `Antitone.lrplugin`. Disable any older copy before enabling the new one.
2. In the plug-in's **Antitone** section, choose **Choose Antitone Application…** and
   select your installed `Antitone.app` or `antitone.exe`. If you skip this, the plug-in
   tries `/Applications/Antitone.app` on macOS and asks for the app if it can't find it.
   On Windows it opens the chooser directly.

## 2. Open and edit one set of originals

Select camera RAW originals in Lightroom and choose **Library → Plug-in Extras →
Edit in Antitone**. For film scans, choose originals from one roll. If Lightroom offers
an existing linked project, open it to continue that edit or choose **Create New Project**
to start again.

In a new project, follow the [film negative setup](getting-started.md#2-check-the-scan-setup)
or [Digital RAW grading](digital-raw.md#2-grade-the-photograph) steps, then return here
to send TIFFs. If you reopened a project, continue from its existing grade.

Finish any active tool edit before sending. Choose **File → Save** to keep an editable
project. If you started a new project from already-linked originals, save to a different
file to keep the old project intact.

## 3. Send TIFFs back to the catalog

Click **Send to Lightroom** in Antitone's header instead of using **File → Export…**.
Antitone writes a TIFF beside each requested RAW using the project's **Rendering**
target. Lightroom imports the TIFFs while Antitone stays open. The photographs sent
are the ones selected in Lightroom at the start of the session, regardless of which
frames you browse in Antitone. Sending again creates new TIFF versions; it doesn't save
the Antitone project.

## Continue an edit later

After you save and close Antitone, **Edit in Antitone** on an original or returned TIFF
offers its linked project. It opens the saved Antitone edit, which can differ from the
version in the TIFF. For an unlinked original, choose **Open Saved Antitone Project…**;
the project must already contain every selected original. If the linked project moved,
choose **Locate Saved Project** to keep its edits. **Save As** copies a project without
changing an established Lightroom link.

If a return fails, retry **Send to Lightroom** or import completed TIFFs manually. Use
**Show Log** in the failure dialog if you need to report the problem.
