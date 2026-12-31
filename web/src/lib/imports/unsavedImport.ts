// What of an import would be lost if the books were locked now: the file being
// imported, and what was changed in it. Locking forgets every staged file.

import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
import {importStore} from "./importStore.svelte";
import {isBookImportStage} from "./qbJournalModel";
import {qbJournalStore} from "./qbJournalStore.svelte";

/** The staged file is in the journal, or its CSV is kept. */
function isWritten(): boolean {
    return isBookImportStage(importStore.staged)
        ? qbJournalStore.commitRequested &&
              !qbJournalStore.committing &&
              qbJournalStore.commitError === null &&
              qbJournalStore.commitResult !== null &&
              !qbJournalStore.changedSinceWrite
        : importStore.writeRequested && !importStore.writeInFlight && importStore.committedError === null && importStore.committed !== null;
}

/** Changes made while reviewing, some of them to entries already in the journal. */
function reviewed(): number {
    return isBookImportStage(importStore.staged)
        ? qbJournalStore.overrideCount + qbJournalStore.journalEditCount
        : importStore.overrideCount + importStore.journalEditCount;
}

holdUnsaved({
    what: "the import you’re reviewing",
    dirty: () => importStore.creating || (importStore.staged !== null && (!isWritten() || reviewed() > 0)),
});
