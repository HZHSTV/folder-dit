use super::*;

impl Controller {
    pub(crate) fn set_filters(
        &mut self,
        criteria: FilterCriteria,
        expression: Option<FilterExpression>,
        expected_revision: Option<&str>,
    ) -> Result<(), String> {
        self.organization_guard()?;
        if expected_revision.is_some_and(|revision| revision != self.model.filter_revision()) {
            return Err("筛选条件已在其他窗口更新，请重新加载后再应用".into());
        }
        criteria.validate()?;
        if let Some(expression) = &expression {
            if criteria != FilterCriteria::default() {
                return Err("使用搜索表达式时，普通筛选条件必须为空".into());
            }
            expression.validate()?;
        }
        // Validate the complete proposal before publishing any field. Date
        // strings retain the existing matching/invalid-date behavior.
        self.model.query = criteria.query;
        self.model.tag_query = criteria.tag_query;
        self.model.date_from_query = criteria.date_from;
        self.model.date_to_query = criteria.date_to;
        self.model.advanced_filters = criteria.advanced;
        self.model.filter_expression = expression;
        Ok(())
    }

    pub(crate) fn reset_filters(&mut self) -> Result<(), String> {
        self.set_filters(FilterCriteria::default(), None, None)
    }

    pub(crate) fn reset_filters_for_project(
        &mut self,
        path: &std::path::Path,
    ) -> Result<(), String> {
        let same_project = self.model.project_root.as_ref().is_some_and(|current| {
            current == path
                || current
                    .canonicalize()
                    .ok()
                    .zip(path.canonicalize().ok())
                    .is_some_and(|(current, next)| current == next)
        });
        if !same_project {
            self.reset_filters()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_filters_reject_invalid_and_stale_proposals_atomically() {
        let mut controller = Controller::default();
        controller
            .set_filters(
                FilterCriteria {
                    query: "old file".into(),
                    tag_query: "old tag".into(),
                    date_from: "20260101".into(),
                    date_to: "20261231".into(),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let revision = controller.model.filter_revision();
        let invalid = AdvancedFilters {
            duration_min: Some(10.0),
            duration_max: Some(1.0),
            ..Default::default()
        };
        assert!(
            controller
                .set_filters(
                    FilterCriteria {
                        query: "new file".into(),
                        tag_query: "new tag".into(),
                        advanced: invalid,
                        ..Default::default()
                    },
                    None,
                    Some(&revision)
                )
                .is_err()
        );
        assert_eq!(controller.model.filter_revision(), revision);
        assert_eq!(controller.model.query, "old file");
        assert_eq!(controller.model.tag_query, "old tag");
        assert_eq!(controller.model.date_from_query, "20260101");
        assert_eq!(controller.model.date_to_query, "20261231");
        assert_eq!(
            controller.model.advanced_filters,
            AdvancedFilters::default()
        );
        let error = controller
            .set_filters(
                FilterCriteria {
                    query: "new".into(),
                    ..Default::default()
                },
                None,
                Some("stale"),
            )
            .unwrap_err();
        assert_eq!(error, "筛选条件已在其他窗口更新，请重新加载后再应用");
        assert_eq!(controller.model.filter_revision(), revision);
        controller
            .set_filters(
                FilterCriteria {
                    query: "new".into(),
                    ..Default::default()
                },
                None,
                Some(&revision),
            )
            .unwrap();
        assert_eq!(controller.model.query, "new");
    }

    #[test]
    fn advanced_filters_project_reset_keeps_same_project_rescans_and_clears_new_projects() {
        let mut controller = Controller::default();
        controller.model.project_root = Some(PathBuf::from("/filter-fixture/first"));
        controller.model.query = "retain".into();
        controller.model.tag_query = "category".into();
        controller.model.date_from_query = "20260101".into();
        controller.model.date_to_query = "20261231".into();
        controller.model.advanced_filters.duration_min = Some(10.0);
        let revision = controller.model.filter_revision();
        controller
            .reset_filters_for_project(std::path::Path::new("/filter-fixture/first"))
            .unwrap();
        assert_eq!(controller.model.filter_revision(), revision);
        controller
            .reset_filters_for_project(std::path::Path::new("/filter-fixture/second"))
            .unwrap();
        assert!(controller.model.query.is_empty());
        assert!(controller.model.tag_query.is_empty());
        assert!(controller.model.date_from_query.is_empty());
        assert!(controller.model.date_to_query.is_empty());
        assert_eq!(
            controller.model.advanced_filters,
            AdvancedFilters::default()
        );
        assert_eq!(
            controller.model.filter_revision(),
            AppModel::default().filter_revision()
        );
    }

    #[test]
    fn filter_expression_project_reset_clears_expression_but_same_project_keeps_it() {
        let mut controller = Controller::default();
        controller.model.project_root = Some(PathBuf::from("/filter-fixture/first"));
        controller
            .set_filters(
                FilterCriteria::default(),
                Some(FilterExpression::Filter {
                    filters: FilterCriteria {
                        tag_query: "Nature".into(),
                        ..Default::default()
                    },
                }),
                None,
            )
            .unwrap();
        let revision = controller.model.filter_revision();
        controller
            .reset_filters_for_project(std::path::Path::new("/filter-fixture/first"))
            .unwrap();
        assert_eq!(controller.model.filter_revision(), revision);
        controller
            .reset_filters_for_project(std::path::Path::new("/filter-fixture/second"))
            .unwrap();
        assert!(controller.model.filter_expression.is_none());
        assert_eq!(
            controller.model.filter_revision(),
            AppModel::default().filter_revision()
        );
    }
}
