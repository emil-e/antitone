# Round-trip through Lightroom Classic

Use the Antitone plug-in to edit camera RAW originals and bring finished TIFFs back
into the Lightroom catalog. Lightroom's Develop edits are not transferred to Antitone.

## 1. Install the plug-in

[Install Antitone](../README.md#download) in its permanent location. In Lightroom,
choose **File → Plug-in Manager**. Disable any older copy of the Antitone plug-in,
then click **Add**.

- **macOS:** Press **⇧⌘G**, enter `/Applications/Antitone.app/Contents/Resources/`
  and press Return. Adjust the path if you installed Antitone elsewhere.
  Select `Antitone.lrplugin` and click **Add Plug-in**.
- **Windows:** Select the `Antitone.lrplugin` folder beside `antitone.exe`.

Leave the plug-in in place so it can find Antitone. To update both, quit Lightroom
and replace the app or the entire Windows folder at the same path. If you move
the installation, add the plug-in again from its new location.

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
