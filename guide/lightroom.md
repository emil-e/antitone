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

Keep the plug-in with Antitone. If you move the installation, add the plug-in
again from its new location.

## 2. Open and edit one set of originals

Select camera RAW originals in Lightroom and choose **Library → Plug-in Extras →
Edit in Antitone**. For film scans, choose originals from one roll. If Lightroom offers
an existing linked project, open it to continue that edit or choose **Create New Project**
to start again.

For a new project, follow the [film](getting-started.md#2-check-the-scan-setup)
or [digital RAW](digital-raw.md#2-set-up-the-photograph) walkthrough from step 2
through grading. Return here instead of exporting.

Use **File → Save** to keep an editable project. If you started over, save to
a different file to keep the previous edit.

## 3. Send TIFFs back to the catalog

Finish any active edit, then click **Send to Lightroom** in Antitone’s header.
This sends the photographs you originally selected in Lightroom, regardless of
the current filmstrip selection.

Antitone writes a TIFF beside each RAW using the project’s [rendering target](rendering-and-export.md#target).
Lightroom imports the TIFFs automatically. Sending again creates new TIFFs;
it doesn’t save the project.

## Continue an edit later

Choose **Edit in Antitone** on an original or returned TIFF to reopen the
linked project. You’ll get the last saved edit, which may differ from the TIFF.

- If you moved the project, choose **Locate Saved Project**.
- For unlinked originals, choose **Open Saved Antitone Project…**. The project
  must contain every selected original.
- **Save As** creates a copy but leaves Lightroom linked to the earlier project.

If a return fails, retry **Send to Lightroom** or import completed TIFFs manually. Use
**Show Log** in the failure dialog if you need to report the problem.
