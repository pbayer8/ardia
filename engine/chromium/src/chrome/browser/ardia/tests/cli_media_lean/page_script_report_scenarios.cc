#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
#include <utility>

#include "ardia/core/ac_page_script_report.h"
#include "chrome/browser/ardia/ac_cli_page_script_id.h"

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

namespace {

using Report = ardiacore::PageScriptReport<std::string>;

bool Took(Report& report, const std::string& document, int32_t script_id) {
  return report.Take() == std::make_pair(document, script_id);
}

bool ReleasedFor(Report& report, const std::string& document) {
  return report.Released() == std::optional<std::string>(document);
}

void AScriptIsReportedOnlyAfterItsDocumentCommits() {
  Report report;
  report.Installed("doc-1", 41);
  CHECK(!report.Ready("doc-1"));
  report.Committed("doc-1");
  CHECK(report.Ready("doc-1"));
  CHECK(Took(report, "doc-1", 41));
  CHECK(!report.Ready("doc-1"));
}

void ACommitBeforeInstallReportsAtInstall() {
  Report report;
  report.Committed("doc-1");
  CHECK(!report.Ready("doc-1"));
  report.Installed("doc-1", 7);
  CHECK(report.Ready("doc-1"));
  CHECK(Took(report, "doc-1", 7));
}

void AScriptFromAnotherDocumentIsDropped() {
  Report report;
  report.Installed("old", 5);
  report.Committed("new");
  CHECK(!report.Ready("new"));
  report.Committed("old");
  CHECK(!report.Ready("old"));
}

void AnInvalidScriptIdIsNeverReported() {
  Report report;
  report.Committed("doc-1");
  report.Installed("doc-1", 0);
  CHECK(!report.Ready("doc-1"));
  report.Installed("doc-1", -3);
  CHECK(!report.Ready("doc-1"));
}

void ReleaseClearsOnlyAReportedScriptAndDropsAPendingOne() {
  Report report;
  CHECK(!report.Released());
  report.Committed("doc-1");
  report.Installed("doc-1", 9);
  CHECK(!report.Released());
  CHECK(!report.Ready("doc-1"));
  report.Installed("doc-1", 10);
  CHECK(report.Ready("doc-1"));
  CHECK(Took(report, "doc-1", 10));
  CHECK(ReleasedFor(report, "doc-1"));
  CHECK(!report.Released());
}

void AClearNamesTheDocumentItsScriptWasReportedFor() {
  Report report;
  report.Committed("doc-1");
  report.Installed("doc-1", 21);
  CHECK(report.Ready("doc-1"));
  CHECK(Took(report, "doc-1", 21));
  report.Committed("doc-2");
  report.Installed("doc-2", 22);
  CHECK(ReleasedFor(report, "doc-1"));
  CHECK(!report.Ready("doc-2"));
}

void TheReplyCarriesItsDocumentAndRefusesAnother() {
  const std::string doc = "11111111-2222-3333-4444-555555555555";
  auto plain = ardia::PageScriptIdReply(doc, 17, nullptr);
  CHECK(plain.has_value());
  CHECK(plain->FindString("documentId") &&
        *plain->FindString("documentId") == doc);
  CHECK(plain->FindString("scriptId") &&
        *plain->FindString("scriptId") == "17");

  auto same = ardia::PageScriptIdReply(doc, 17, &doc);
  CHECK(same.has_value());
  CHECK(same->FindString("scriptId") &&
        *same->FindString("scriptId") == "17");

  const std::string earlier = "99999999-2222-3333-4444-555555555555";
  auto moved = ardia::PageScriptIdReply(doc, 17, &earlier);
  CHECK(!moved.has_value());
  CHECK(moved.error() == ardia::kPageScriptDocumentChanged);

  auto none = ardia::PageScriptIdReply(doc, std::nullopt, nullptr);
  CHECK(none.has_value());
  CHECK(none->Find("scriptId") && none->Find("scriptId")->is_none());

  auto gone = ardia::PageScriptIdReply(std::nullopt, 17, nullptr);
  CHECK(gone.has_value());
  CHECK(gone->Find("documentId")->is_none());
  CHECK(gone->Find("scriptId")->is_none());
  CHECK(!ardia::PageScriptIdReply(std::nullopt, 17, &doc).has_value());
}

void AWaitWhilePrerenderingKeepsTheScriptForActivation() {
  Report report;
  report.Committed("doc-1");
  report.Installed("doc-1", 12);
  CHECK(report.Ready("doc-1"));
  CHECK(report.Ready("doc-1"));
  CHECK(Took(report, "doc-1", 12));
}

}

int main() {
  AScriptIsReportedOnlyAfterItsDocumentCommits();
  ACommitBeforeInstallReportsAtInstall();
  AScriptFromAnotherDocumentIsDropped();
  AnInvalidScriptIdIsNeverReported();
  ReleaseClearsOnlyAReportedScriptAndDropsAPendingOne();
  AWaitWhilePrerenderingKeepsTheScriptForActivation();
  AClearNamesTheDocumentItsScriptWasReportedFor();
  TheReplyCarriesItsDocumentAndRefusesAnother();
  std::printf("page script report scenarios passed\n");
  return 0;
}
