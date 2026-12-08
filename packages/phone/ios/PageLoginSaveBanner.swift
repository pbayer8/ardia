import ArdiaBrowser
import UIKit

@MainActor
final class PageLoginSaveBanner: UIView {
  private let glass = UIVisualEffectView(effect: UIGlassEffect(style: .regular))
  private var onAction: ((Action) -> Void)?
  private var answered = false

  enum Action {
    case accept
    case never
    case dismiss
  }

  init(origin: String, username: String, updating: Bool, onAction: @escaping @MainActor (Action) -> Void) {
    self.onAction = onAction
    super.init(frame: .zero)
    accessibilityIdentifier = "passwordSaveBanner"
    layer.shadowColor = UIColor.black.cgColor
    layer.shadowOpacity = 0.14
    layer.shadowRadius = 18
    layer.shadowOffset = CGSize(width: 0, height: 8)

    glass.layer.cornerRadius = 22
    glass.layer.cornerCurve = .continuous
    glass.clipsToBounds = true
    glass.translatesAutoresizingMaskIntoConstraints = false
    addSubview(glass)
    NSLayoutConstraint.activate([
      glass.topAnchor.constraint(equalTo: topAnchor),
      glass.bottomAnchor.constraint(equalTo: bottomAnchor),
      glass.leadingAnchor.constraint(equalTo: leadingAnchor),
      glass.trailingAnchor.constraint(equalTo: trailingAnchor),
    ])

    let badge = UIView()
    badge.backgroundColor = UIColor.tintColor.withAlphaComponent(0.14)
    badge.layer.cornerRadius = 17
    badge.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      badge.widthAnchor.constraint(equalToConstant: 34),
      badge.heightAnchor.constraint(equalToConstant: 34),
    ])

    let icon = UIImageView(image: UIImage(systemName: "key.fill", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold)))
    icon.tintColor = .tintColor
    icon.translatesAutoresizingMaskIntoConstraints = false
    badge.addSubview(icon)
    NSLayoutConstraint.activate([
      icon.centerXAnchor.constraint(equalTo: badge.centerXAnchor),
      icon.centerYAnchor.constraint(equalTo: badge.centerYAnchor),
    ])

    let titleLabel = UILabel()
    titleLabel.text = updating ? String(localized: "Update Password?") : String(localized: "Save Password?")
    titleLabel.font = UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: UIFont.systemFont(ofSize: 15, weight: .semibold))
    titleLabel.adjustsFontForContentSizeCategory = true
    titleLabel.textColor = .label
    titleLabel.numberOfLines = 1

    let displayUser = username.isEmpty ? String(localized: "No username") : username
    let displayHost = Self.shortHost(origin)
    let subtitleLabel = UILabel()
    subtitleLabel.text = "\(displayUser) · \(displayHost)"
    subtitleLabel.font = UIFontMetrics(forTextStyle: .footnote).scaledFont(for: UIFont.systemFont(ofSize: 13, weight: .regular))
    subtitleLabel.adjustsFontForContentSizeCategory = true
    subtitleLabel.textColor = .secondaryLabel
    subtitleLabel.lineBreakMode = .byTruncatingMiddle
    subtitleLabel.numberOfLines = 1

    let textStack = UIStackView(arrangedSubviews: [titleLabel, subtitleLabel])
    textStack.axis = .vertical
    textStack.spacing = 1
    textStack.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

    var closeConfig = UIButton.Configuration.plain()
    closeConfig.image = UIImage(systemName: "xmark", withConfiguration: UIImage.SymbolConfiguration(pointSize: 12, weight: .bold))
    closeConfig.baseForegroundColor = .secondaryLabel
    closeConfig.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 6, bottom: 6, trailing: 6)
    let closeButton = UIButton(configuration: closeConfig, primaryAction: UIAction { [weak self] _ in
      self?.finish(.dismiss)
    })
    closeButton.accessibilityIdentifier = "passwordSaveDismiss"
    closeButton.accessibilityLabel = String(localized: "Not Now")
    closeButton.setContentHuggingPriority(.required, for: .horizontal)
    closeButton.setContentCompressionResistancePriority(.required, for: .horizontal)

    let headerRow = UIStackView(arrangedSubviews: [badge, textStack, closeButton])
    headerRow.axis = .horizontal
    headerRow.alignment = .center
    headerRow.spacing = 10

    var primaryConfig = UIButton.Configuration.filled()
    primaryConfig.cornerStyle = .capsule
    primaryConfig.title = updating ? String(localized: "Update") : String(localized: "Save")
    primaryConfig.contentInsets = NSDirectionalEdgeInsets(top: 7, leading: 16, bottom: 7, trailing: 16)
    primaryConfig.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { incoming in
      var out = incoming
      out.font = UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: UIFont.systemFont(ofSize: 14, weight: .semibold))
      return out
    }
    let primaryButton = UIButton(configuration: primaryConfig, primaryAction: UIAction { [weak self] _ in
      UIImpactFeedbackGenerator(style: .light).impactOccurred()
      self?.finish(.accept)
    })
    primaryButton.accessibilityIdentifier = "passwordSaveAccept"

    var secondaryConfig = UIButton.Configuration.gray()
    secondaryConfig.cornerStyle = .capsule
    secondaryConfig.title = updating ? String(localized: "Not Now") : String(localized: "Never for This Site")
    secondaryConfig.baseForegroundColor = .secondaryLabel
    secondaryConfig.contentInsets = NSDirectionalEdgeInsets(top: 7, leading: 14, bottom: 7, trailing: 14)
    secondaryConfig.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { incoming in
      var out = incoming
      out.font = UIFontMetrics(forTextStyle: .footnote).scaledFont(for: UIFont.systemFont(ofSize: 13, weight: .medium))
      return out
    }
    let secondaryButton = UIButton(configuration: secondaryConfig, primaryAction: UIAction { [weak self] _ in
      self?.finish(updating ? .dismiss : .never)
    })
    secondaryButton.accessibilityIdentifier = updating ? "passwordSaveNotNow" : "passwordSaveNever"

    let actionsRow = UIStackView(arrangedSubviews: [secondaryButton, UIView(), primaryButton])
    actionsRow.axis = .horizontal
    actionsRow.alignment = .center
    actionsRow.spacing = 8

    let rootStack = UIStackView(arrangedSubviews: [headerRow, actionsRow])
    rootStack.axis = .vertical
    rootStack.spacing = 10
    rootStack.translatesAutoresizingMaskIntoConstraints = false
    glass.contentView.addSubview(rootStack)
    NSLayoutConstraint.activate([
      rootStack.topAnchor.constraint(equalTo: glass.contentView.topAnchor, constant: 12),
      rootStack.bottomAnchor.constraint(equalTo: glass.contentView.bottomAnchor, constant: -12),
      rootStack.leadingAnchor.constraint(equalTo: glass.contentView.leadingAnchor, constant: 14),
      rootStack.trailingAnchor.constraint(equalTo: glass.contentView.trailingAnchor, constant: -12),
    ])

    let pan = UIPanGestureRecognizer(target: self, action: #selector(dragged(_:)))
    addGestureRecognizer(pan)
  }

  required init?(coder: NSCoder) { nil }

  func present(in host: PageView) {
    host.attachPasswordSaveBanner(self)
    alpha = 0
    transform = CGAffineTransform(translationX: 0, y: -18)
    UIView.animate(withDuration: 0.22, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) {
      self.alpha = 1
      self.transform = .identity
    }
  }

  func dismiss(animated: Bool) {
    onAction = nil
    answered = true
    guard superview != nil else { return }
    if !animated {
      removeFromSuperview()
      return
    }
    UIView.animate(withDuration: 0.16, delay: 0, options: [.curveEaseIn, .beginFromCurrentState]) {
      self.alpha = 0
      self.transform = CGAffineTransform(translationX: 0, y: -16)
    } completion: { _ in
      MainActor.assumeIsolated { self.removeFromSuperview() }
    }
  }

  private func finish(_ action: Action) {
    guard !answered else { return }
    answered = true
    let callback = onAction
    onAction = nil
    dismiss(animated: true)
    callback?(action)
  }

  @objc private func dragged(_ gesture: UIPanGestureRecognizer) {
    let dy = gesture.translation(in: self).y
    switch gesture.state {
    case .changed:
      let offset = dy < 0 ? dy : dy * 0.2
      transform = CGAffineTransform(translationX: 0, y: offset)
      alpha = max(0.35, 1 + min(0, dy) / 72)
    case .ended, .cancelled:
      let velocity = gesture.velocity(in: self).y
      if dy < -24 || velocity < -300 {
        finish(.dismiss)
      } else {
        UIView.animate(withDuration: 0.18, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) {
          self.transform = .identity
          self.alpha = 1
        }
      }
    default:
      break
    }
  }

  private static func shortHost(_ origin: String) -> String {
    guard let url = URL(string: origin), let host = url.host else { return origin }
    if let port = url.port { return "\(host):\(port)" }
    return host
  }
}

extension PageView {
  @MainActor
  func attachPasswordSaveBanner(_ banner: PageLoginSaveBanner) {
    passwordSaveBanner?.dismiss(animated: false)
    passwordSaveBanner = banner
    addSubview(banner)
    bringPasswordChromeToFront()
    layoutPasswordSaveBanner()
  }

  @MainActor
  func layoutPasswordSaveBanner() {
    guard let banner = passwordSaveBanner, banner.superview === self else { return }
    let targetWidth = min(max(0, bounds.width - KeyboardVisibilityRules.saveBannerHorizontalMargin * 2), KeyboardVisibilityRules.saveBannerMaxWidth)
    let fitting = banner.systemLayoutSizeFitting(
      CGSize(width: targetWidth, height: UIView.layoutFittingCompressedSize.height),
      withHorizontalFittingPriority: .required,
      verticalFittingPriority: .fittingSizeLevel
    )
    let frame = KeyboardVisibilityRules.saveBannerFrame(fittingHeight: fitting.height, viewBounds: bounds, safeTop: safeAreaInsets.top)
    if banner.bounds.size != frame.size || banner.center != CGPoint(x: frame.midX, y: frame.midY) {
      banner.bounds = CGRect(origin: .zero, size: frame.size)
      banner.center = CGPoint(x: frame.midX, y: frame.midY)
    }
  }
}
