import ArdiaShared
import Foundation

public enum PageMediaScript {
  public static let handlerName = "ardiaMedia"
  public static let commandName = "__ardiaMediaCommand"
  static let keepsPlayingPlaceholder = "__ARDIA_MEDIA_KEEPS_PLAYING__"
  static let pausedHoldPlaceholder = "__ARDIA_MEDIA_PAUSED_HOLD_MS__"
  public static let pausedHold: TimeInterval = 600

  static let transportPlaceholder = "__ARDIA_MEDIA_TRANSPORT__"

  public static func source(keepsPlaying: Bool, pausedHold: TimeInterval = pausedHold) -> String {
    body
      .replacingOccurrences(of: transportPlaceholder, with: transport)
      .replacingOccurrences(of: keepsPlayingPlaceholder, with: keepsPlaying ? "true" : "false")
      .replacingOccurrences(of: pausedHoldPlaceholder, with: String(Int((max(0, pausedHold) * 1000).rounded())))
  }

  static let body: String = {
    guard let url = SharedResources.bundle.url(forResource: "ardia-page-media", withExtension: "js", subdirectory: "Scripts/PageMedia"),
          let text = try? String(contentsOf: url, encoding: .utf8) else { return "" }
    guard let controlsURL = SharedResources.bundle.url(forResource: "ardia-page-media-controls", withExtension: "js", subdirectory: "Scripts/PageMedia"),
          let controls = try? String(contentsOf: controlsURL, encoding: .utf8) else { return "" }
    return text.replacingOccurrences(of: "__ARDIA_MEDIA_CONTROLS__", with: controls)
  }()

  static let transport = #"""
  (() => {
    if (Object.prototype.hasOwnProperty.call(window, "\#(commandName)")) return null;
    const handlers = window.webkit && window.webkit.messageHandlers;
    const channel = handlers && handlers.\#(handlerName);
    if (!channel) return null;
    const post = channel.postMessage.bind(channel);
    const listen = (command) => Object.defineProperty(window, "\#(commandName)", { value: command, configurable: false, enumerable: false, writable: false });
    return { post, listen };
  })()
  """#
}
