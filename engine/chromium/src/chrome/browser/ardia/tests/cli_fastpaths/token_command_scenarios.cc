#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>

#include "base/json/json_reader.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_token_command.h"

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

namespace {

size_t Occurrences(const std::string& text, const std::string& needle) {
  size_t count = 0;
  for (size_t at = text.find(needle); at != std::string::npos;
       at = text.find(needle, at + needle.size())) {
    ++count;
  }
  return count;
}

std::string Dispatched(const std::string& message, base::DictValue* validated) {
  std::optional<base::DictValue> command = ardia::ReadTokenCommand(message);
  CHECK(command.has_value());
  std::optional<std::string> canonical = ardia::CanonicalTokenCommand(*command);
  CHECK(canonical.has_value());
  std::optional<base::DictValue> reread = base::JSONReader::ReadDict(*canonical);
  CHECK(reread.has_value());
  CHECK(ardia::CanonicalTokenCommand(*reread) == canonical);
  *validated = std::move(*command);
  return *canonical;
}

void TestDispatchedBytesAreTheValidatedCommand() {
  base::DictValue validated;
  std::string sent = Dispatched(
      R"({"id":10,"method":"Page.navigate","method":"Runtime.evaluate","params":{"expression":"1"}})",
      &validated);
  CHECK(Occurrences(sent, "\"method\"") == 1);
  CHECK(sent.find(*validated.FindString("method")) != std::string::npos);
  CHECK(sent.find("Page.navigate") == std::string::npos ||
        *validated.FindString("method") == "Page.navigate");

  sent = Dispatched(
      "{\"id\":11,\"\\u006dethod\":\"Runtime.evaluate\",\"params\":{\"expression\":\"1\"}}",
      &validated);
  CHECK(sent.find("\\u006d") == std::string::npos);
  CHECK(Occurrences(sent, "\"method\":\"Runtime.evaluate\"") == 1);

  sent = Dispatched(
      R"({"id":12,"method":"Target.attachToTarget","params":{"targetId":"T1","targetId":"T2","flatten":true}})",
      &validated);
  const std::string* target = validated.FindDict("params")->FindString("targetId");
  CHECK(target);
  CHECK(Occurrences(sent, "\"targetId\"") == 1);
  CHECK(sent.find("\"targetId\":\"" + *target + "\"") != std::string::npos);

  sent = Dispatched(
      "{\"id\":13,\"method\":\"Target.attachToTarget\",\"params\":{\"targetId\":\"T1\",\"target\\u0049d\":\"T2\",\"flatten\":true}}",
      &validated);
  CHECK(Occurrences(sent, "\"targetId\"") == 1);
  CHECK(sent.find("\\u0049") == std::string::npos);

  sent = Dispatched(
      R"( { "id" : 14 , "method" : "Page.enable" , "sessionId" : "S1" } )",
      &validated);
  CHECK(sent.front() == '{' && sent.back() == '}');
  CHECK(sent.find(' ') == std::string::npos);

  sent = Dispatched(
      R"({"id":15,"method":"Input.dispatchKeyEvent","params":{"list":[{"k":1},{"k":1,"k":2}]}})",
      &validated);
  CHECK(Occurrences(sent, "\"k\"") == 2);

  sent = Dispatched(
      R"({"id":16,"method":"Runtime.evaluate","params":{"expression":"const s = \"a\\\"b{}[]\"; 1+1","returnByValue":true}})",
      &validated);
  CHECK(*validated.FindDict("params")->FindString("expression") ==
        "const s = \"a\\\"b{}[]\"; 1+1");
}

void TestOnlyObjectsAreCommands() {
  CHECK(!ardia::ReadTokenCommand("").has_value());
  CHECK(!ardia::ReadTokenCommand("[]").has_value());
  CHECK(!ardia::ReadTokenCommand("1").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":1,"method":"Runtime.evaluate"} x)").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":1,"method":"Runtime.evaluate")").has_value());
}

void TestReaderFollowsRfc8259() {
  std::optional<base::DictValue> accented =
      ardia::ReadTokenCommand("{\"m\\u00e9thod\":\"x\"}");
  CHECK(accented.has_value());
  CHECK(accented->FindString("m\xc3\xa9thod"));
  std::optional<base::DictValue> emoji =
      ardia::ReadTokenCommand("{\"e\":\"\\ud83d\\ude00\"}");
  CHECK(emoji.has_value() && *emoji->FindString("e") == "\xf0\x9f\x98\x80");
  CHECK(!ardia::ReadTokenCommand("{\"e\":\"\\ud83d\"}").has_value());
  CHECK(!ardia::ReadTokenCommand("{\"e\":\"\\ude00\"}").has_value());
  CHECK(!ardia::ReadTokenCommand("{\"e\":\"a\nb\"}").has_value());
  CHECK(ardia::ReadTokenCommand("{\"e\":\"a\\nb\"}").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":01})").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":1.})").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":1e})").has_value());
  CHECK(!ardia::ReadTokenCommand(R"({"id":-})").has_value());
  CHECK(!ardia::ReadTokenCommand("-").has_value());
  CHECK(!base::JSONReader::Read("-").has_value());
  std::optional<base::DictValue> big = ardia::ReadTokenCommand(R"({"id":99999999999,"n":-0,"f":1.5e2})");
  CHECK(big.has_value());
  CHECK(!big->FindInt("id").has_value() && big->FindDouble("id") == 99999999999.0);
  CHECK(big->FindInt("n") == 0 && big->FindDouble("f") == 150.0);
  CHECK(!ardia::ReadTokenCommand(R"({"id":1e999})").has_value());
}

void TestLargeCommandsRoundTrip() {
  base::DictValue validated;
  const std::string big = std::string(R"({"id":30,"method":"Runtime.evaluate","params":{"expression":")") +
                          std::string(65536, 'x') + R"("}})";
  const std::string sent = Dispatched(big, &validated);
  CHECK(sent.size() >= 65536);
}

}

int main() {
  TestDispatchedBytesAreTheValidatedCommand();
  TestOnlyObjectsAreCommands();
  TestReaderFollowsRfc8259();
  TestLargeCommandsRoundTrip();
  std::printf("token command scenarios passed\n");
  return 0;
}
