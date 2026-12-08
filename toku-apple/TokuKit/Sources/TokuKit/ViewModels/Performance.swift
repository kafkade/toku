import os

/// Signposts for the N-06 responsiveness measurements (#279): each interval runs from a user's
/// action to the state it produces on screen. Instruments (os_signpost, subsystem
/// `com.kafkade.toku`) and the hand-run `PerformanceUITests` read them; they cost nothing
/// measurable when nobody is recording.
public enum Performance {
    public static let subsystem = "com.kafkade.toku"
    public static let category = "performance"
    static let signposter = OSSignposter(subsystem: subsystem, category: category)
}
