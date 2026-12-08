use std::fmt::Display;
use std::future::Future;
use std::path::PathBuf;

pub async fn chosen_path<E: Display>(
    answer: impl Future<Output = Result<anyhow::Result<Option<Vec<PathBuf>>>, E>>,
    picker: &str,
) -> Option<PathBuf> {
    single_path(answer.await).unwrap_or_else(|problem| {
        log::error!("the {picker} picker {problem}");
        None
    })
}

fn single_path<E: Display>(
    answer: Result<anyhow::Result<Option<Vec<PathBuf>>>, E>,
) -> Result<Option<PathBuf>, String> {
    match answer {
        Ok(Ok(None)) => Ok(None),
        Ok(Ok(Some(paths))) => match <[PathBuf; 1]>::try_from(paths) {
            Ok([path]) => Ok(Some(path)),
            Err(paths) if paths.is_empty() => Ok(None),
            Err(paths) => Err(format!("returned {} paths instead of one", paths.len())),
        },
        Ok(Err(error)) => Err(format!("failed: {error:#}")),
        Err(error) => Err(format!("closed without an answer: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{chosen_path, single_path};
    use futures::executor::block_on;
    use std::path::PathBuf;

    type Answer = Result<anyhow::Result<Option<Vec<PathBuf>>>, &'static str>;

    fn chosen(answer: Answer) -> Option<PathBuf> {
        block_on(chosen_path(async { answer }, "test"))
    }

    #[test]
    fn picks_the_one_chosen_path() {
        let answer: Answer = Ok(Ok(Some(vec![PathBuf::from("bookmarks.html")])));
        assert_eq!(chosen(answer), Some(PathBuf::from("bookmarks.html")));
    }

    #[test]
    fn cancelling_or_choosing_nothing_is_not_a_problem() {
        assert_eq!(single_path::<&str>(Ok(Ok(None))), Ok(None));
        assert_eq!(single_path::<&str>(Ok(Ok(Some(Vec::new())))), Ok(None));
    }

    #[test]
    fn more_than_one_path_chooses_nothing_and_is_logged() {
        let answer: Answer = Ok(Ok(Some(vec![
            PathBuf::from("bookmarks.html"),
            PathBuf::from("other.html"),
        ])));
        assert_eq!(
            single_path(answer),
            Err("returned 2 paths instead of one".to_owned())
        );
        let answer: Answer = Ok(Ok(Some(vec![
            PathBuf::from("bookmarks.html"),
            PathBuf::from("other.html"),
        ])));
        assert_eq!(chosen(answer), None);
    }

    #[test]
    fn failed_and_dropped_pickers_choose_nothing_and_are_logged() {
        assert_eq!(
            single_path::<&str>(Ok(Err(anyhow::anyhow!("Show failed")))),
            Err("failed: Show failed".to_owned())
        );
        assert_eq!(
            single_path(Err("canceled")),
            Err("closed without an answer: canceled".to_owned())
        );
        assert_eq!(chosen(Err("canceled")), None);
    }
}
