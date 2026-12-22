use prokrust_api::{RequestContext, TargetRelationVisibility, TrainingAnchors, TrainingModel};
use serde_json::{Value, json};

#[test]
fn fractional_experts_require_visible_history_and_stable_eligibility() {
    use prokrust_api::{ExpertOverrides, LinkTraining, RelationVisibility, TrainingStudyGrid};
    let history: RelationVisibility =
        serde_json::from_value(json!({"targetRelation":"HistoricalOnly"})).unwrap();
    let simple: LinkTraining =
        serde_json::from_value(json!({"experts":{"repeat":0,"seasonality":0.75}})).unwrap();
    assert!(simple.validate_for_visibility(None).is_err());
    simple.validate_for_visibility(Some(&history)).unwrap();
    assert_eq!(simple.eligibility(), (false, true));
    let grid =
        |raw| serde_json::from_value::<TrainingStudyGrid>(json!({"expertPlans":[raw]})).unwrap();
    grid(json!({"repeat":0,"discovery":0.42}))
        .validate_expert_plans(Some(&simple))
        .unwrap();
    for mismatch in [
        json!({"repeat":1}),
        json!({"discovery":0}),
        json!({"repeat":0,"discovery":0}),
    ] {
        assert!(grid(mismatch).validate_expert_plans(Some(&simple)).is_err());
    }
    let baseline = grid(json!({"seasonality":0}));
    assert!(
        baseline
            .validate_expert_plans_for_visibility(None, None)
            .is_err()
    );
    baseline
        .validate_expert_plans_for_visibility(None, Some(&history))
        .unwrap();
    for bad in [
        json!({"excludeSeen":true}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":2}),
        json!({"negativeSampling":"Stratified"}),
    ] {
        let mut raw = bad;
        raw["experts"] = json!({"repeat":1});
        assert!(
            serde_json::from_value::<LinkTraining>(raw)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    for v in [
        json!(-1),
        json!(1.01),
        json!(null),
        json!("0.1"),
        json!(false),
    ] {
        assert!(serde_json::from_value::<ExpertOverrides>(json!({"repeat":v})).is_err());
        assert!(
            serde_json::from_value::<LinkTraining>(json!({"experts":{"seasonality":v}})).is_err()
        );
    }
    for v in [json!({}), json!({"repeat":0,"discovery":0})] {
        assert!(
            serde_json::from_value::<ExpertOverrides>(v)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}

#[test]
fn exclude_seen_is_an_explicit_template_policy_without_a_feature_dependency() {
    use prokrust_api::{LinkTraining, RelationVisibility};
    let history: RelationVisibility =
        serde_json::from_value(json!({"targetRelation":"HistoricalOnly"})).unwrap();
    let legacy: LinkTraining = serde_json::from_value(json!({"excludeSeen":false})).unwrap();
    assert_eq!(serde_json::to_value(legacy).unwrap(), json!({}));
    for sampler in ["Uniform", "MixedHard", "Stratified", "UniformEligible"] {
        let mut raw = json!({"excludeSeen":true,"negativeSampling":sampler});
        if sampler == "MixedHard" {
            raw["hardPoolSize"] = json!(2);
        }
        let policy: LinkTraining = serde_json::from_value(raw).unwrap();
        assert!(policy.validate_for_visibility(None).is_err());
        assert_eq!(
            policy.validate_for_visibility(Some(&history)).is_ok(),
            matches!(sampler, "Uniform" | "UniformEligible")
        );
    }
    let default: LinkTraining = serde_json::from_value(json!({"excludeSeen":true})).unwrap();
    assert!(default.validate_for_visibility(None).is_err());
    default.validate_for_visibility(Some(&history)).unwrap();
    assert_eq!(
        serde_json::to_value(default).unwrap(),
        json!({"excludeSeen":true})
    );
    let invalid: LinkTraining =
        serde_json::from_value(json!({"excludeSeen":true,"pairFeatures":"HistoryV1"})).unwrap();
    assert!(invalid.validate_for_visibility(Some(&history)).is_err());
    let policy: LinkTraining=serde_json::from_value(json!({"excludeSeen":true,"negativeSampling":"UniformEligible","pairFeatures":"HistoryV1","experts":{}})).unwrap();
    policy.validate_for_visibility(Some(&history)).unwrap();
    assert!(serde_json::from_value::<LinkTraining>(json!({"excludeSeen":"true"})).is_err());
}

#[test]
fn temporal_expert_grid_defaults_and_rejects_inapplicable_profiles() {
    use prokrust_api::{LinkTraining, TrainingStudyGrid};
    let policy: LinkTraining = serde_json::from_value(json!({
        "negativeSampling":"UniformEligible","pairFeatures":"HistoryV1","experts":{"recencyScale":2000}
    })).unwrap();
    policy.validate().unwrap();
    let expert = policy.experts.unwrap();
    assert_eq!(expert.recency_scale, 2000);
    assert_eq!(expert.peer_weight, 1000);
    let mut grid: TrainingStudyGrid =
        serde_json::from_value(json!({"expertPlans":[{},{"discoveryWeight":1250}]})).unwrap();
    assert!(grid.validate_expert_plans(None).is_err());
    assert!(
        grid.validate_expert_plans(Some(&LinkTraining::default()))
            .is_err()
    );
    grid.validate_expert_plans(Some(&policy)).unwrap();
    assert_eq!(grid.expert_plans[1].recency_scale, 1000);
    assert_eq!(grid.expert_plans[1].discovery_weight, 1250);
    grid.expert_plans[0].peer_weight = 4001;
    assert!(grid.validate_expert_plans(Some(&policy)).is_err());
    grid.expert_plans = vec![expert; 17];
    assert!(grid.validate_expert_plans(Some(&policy)).is_err());
    let mut invalid = policy;
    invalid.pair_features = None;
    assert!(invalid.validate().is_err());
    assert_eq!(
        serde_json::to_value(TrainingStudyGrid::default()).unwrap(),
        json!({})
    );
}

fn anchors(options: Value) -> TrainingAnchors {
    let mut spec = json!({"start": "2025-01-01T00:00:00Z", "end":"2026-01-01T00:00:00Z"});
    spec.as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    serde_json::from_value(spec).unwrap()
}

#[test]
fn schedules_and_events_are_mutually_exclusive_and_round_trip() {
    let event = json!({"table":"orders","entityRelation":"orders-user_id-users"});
    for options in [json!({"step":"30d"}), json!({"event": event})] {
        let a = anchors(options.clone());
        a.validate().unwrap();
        let mut wire = serde_json::to_value(a).unwrap();
        wire.as_object_mut().unwrap().remove("start");
        wire.as_object_mut().unwrap().remove("end");
        assert_eq!(wire, options);
    }
    for options in [
        json!({}),
        json!({"step":"1h","event":event}),
        json!({"step":"0m"}),
        json!({"step":"1mo","end":"2024-01-01T00:00:00Z"}),
        json!({"step":"10h","start":"bad"}),
        json!({"event":{"table":"orders","entityRelation":"edge__reverse"}}),
        json!({"event":{"table":"$(OTHER)","entityRelation":"edge"}}),
    ] {
        assert!(anchors(options).validate().is_err());
    }
}

#[test]
fn target_history_is_opt_in() {
    let mut wire = json!({"family":"HeteroCountTimeV2","hiddenDimension":8,"layers":1,"fanout":[2],
        "temporalStrategy":"Last","dropout":0.0,"learningRate":0.01,"batchSize":2,"maxEpochs":1,"earlyStoppingPatience":1});
    let model: TrainingModel = serde_json::from_value(wire.clone()).unwrap();
    assert!(model.relation_visibility.is_none());
    assert_eq!(serde_json::to_value(model).unwrap(), wire);
    wire["relationVisibility"] = json!({"targetRelation":"HistoricalOnly"});
    let model: TrainingModel = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        model.relation_visibility.unwrap().target_relation,
        TargetRelationVisibility::HistoricalOnly
    );
    wire["relationVisibility"]["targetRelation"] = json!("All");
    assert!(serde_json::from_value::<TrainingModel>(wire).is_err());
}

#[test]
fn context_is_bounded_and_aliases_cannot_expand_environment_variables() {
    let valid = json!({"tables":[{"alias":"order_items","maxRows":1024}],"maxBytes":1048576});
    let context: RequestContext = serde_json::from_value(valid.clone()).unwrap();
    context.validate().unwrap();
    assert_eq!(serde_json::to_value(context).unwrap(), valid);
    let mut options = valid.clone();
    options["maxStalenessSeconds"] = json!(2592000);
    options["excludeContextCandidates"] = json!(true);
    serde_json::from_value::<RequestContext>(options)
        .unwrap()
        .validate()
        .unwrap();
    for (path, value) in [
        ("/tables", json!([])),
        ("/tables", json!([valid["tables"][0], valid["tables"][0]])),
        ("/tables", json!(vec![valid["tables"][0].clone(); 17])),
        ("/tables/0/alias", json!("$(AWS_REGION)")),
        ("/tables/0/maxRows", json!(0)),
        ("/tables/0/maxRows", json!(1025)),
        ("/maxBytes", json!(0)),
        ("/maxBytes", json!(1048577)),
        ("/maxStalenessSeconds", json!(2592001)),
    ] {
        let mut wire = valid.clone();
        if path == "/maxStalenessSeconds" {
            wire["maxStalenessSeconds"] = value;
        } else {
            *wire.pointer_mut(path).unwrap() = value;
        }
        assert!(
            serde_json::from_value::<RequestContext>(wire)
                .unwrap()
                .validate()
                .is_err(),
            "{path}"
        );
    }
    let mut unknown = valid;
    unknown["env"] = json!({});
    assert!(serde_json::from_value::<RequestContext>(unknown).is_err());
}

#[test]
fn mixed_hard_requires_a_bounded_pool_and_preserves_omitted_controls() {
    use prokrust_api::LinkTraining;
    for options in [
        json!({}),
        json!({"negativeSampling":"Uniform"}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":2}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":32}),
    ] {
        let settings: LinkTraining = serde_json::from_value(options.clone()).unwrap();
        settings.validate().unwrap();
        assert_eq!(serde_json::to_value(settings).unwrap(), options);
    }
    for options in [
        json!({"negativeSampling":"MixedHard"}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":1}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":33}),
        json!({"negativeSampling":"Uniform","hardPoolSize":2}),
        json!({"hardPoolSize":2}),
    ] {
        assert!(
            serde_json::from_value::<LinkTraining>(options)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    for options in [
        json!({"negativeSampling":"Hard"}),
        json!({"hardPoolSize":2.5}),
        json!({"futureFacts":true}),
    ] {
        assert!(serde_json::from_value::<LinkTraining>(options).is_err());
    }
}

#[test]
fn repeat_sampling_and_pair_inputs_require_visible_history() {
    use prokrust_api::{LinkTraining, RelationVisibility, TargetRelationVisibility};
    let masked = RelationVisibility {
        target_relation: TargetRelationVisibility::Masked,
    };
    let visible = RelationVisibility {
        target_relation: TargetRelationVisibility::HistoricalOnly,
    };
    for name in ["UniformEligible", "Stratified"] {
        for raw in [
            json!({"negativeSampling": name}),
            json!({"negativeSampling": name,"pairFeatures":"HistoryV1"}),
        ] {
            let options: LinkTraining = serde_json::from_value(raw.clone()).unwrap();
            assert!(options.validate_for_visibility(None).is_err());
            assert!(options.validate_for_visibility(Some(&masked)).is_err());
            options.validate_for_visibility(Some(&visible)).unwrap();
            assert_eq!(serde_json::to_value(options).unwrap(), raw);
        }
    }
    for raw in [
        json!({"pairFeatures":"HistoryV1"}),
        json!({"negativeSampling":"MixedHard","hardPoolSize":4,"pairFeatures":"HistoryV1"}),
        json!({"negativeSampling":"Stratified","hardPoolSize":2}),
    ] {
        let options: LinkTraining = serde_json::from_value(raw).unwrap();
        assert!(options.validate_for_visibility(Some(&visible)).is_err());
    }
    assert!(serde_json::from_value::<LinkTraining>(json!({"pairFeatures":"HistoryV2"})).is_err());
}

#[test]
fn pairwise_link_loss_requires_a_ranking_checkpoint_independent_of_sampling() {
    use prokrust_api::{LinkTraining, ValidationMetric};
    for options in [
        json!({"loss":"BprWithBce"}),
        json!({"loss":"BprWithBce","negativeSampling":"MixedHard","hardPoolSize":8}),
    ] {
        let settings: LinkTraining = serde_json::from_value(options.clone()).unwrap();
        settings.validate().unwrap();
        for metric in [ValidationMetric::NdcgAtK, ValidationMetric::RecallAtK] {
            settings.validate_checkpoint(Some(&metric)).unwrap();
        }
        for metric in [
            None,
            Some(ValidationMetric::TaskLoss),
            Some(ValidationMetric::Mae),
        ] {
            assert!(settings.validate_checkpoint(metric.as_ref()).is_err());
        }
        assert_eq!(serde_json::to_value(settings).unwrap(), options);
    }
    for options in [json!({}), json!({"loss":"BinaryCrossEntropyWithLogits"})] {
        let settings: LinkTraining = serde_json::from_value(options).unwrap();
        settings.validate_checkpoint(None).unwrap();
    }
    assert!(serde_json::from_value::<LinkTraining>(json!({"loss":"Bpr"})).is_err());
}

#[test]
fn independent_fit_is_explicit_and_requires_compatible_controls() {
    use prokrust_api::{ModelFamily, ResourceRequirements};
    let mut wire = json!({"hiddenDimension":8,"layers":1,"fanout":[2],"temporalStrategy":"Last",
        "dropout":0.0,"learningRate":0.01,"batchSize":2,"maxEpochs":1,"earlyStoppingPatience":1});
    let mut resources: ResourceRequirements =
        serde_json::from_value(json!({"requests":{"cpu":"2"}})).unwrap();
    let legacy: TrainingModel = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(legacy.family, ModelFamily::HeteroCountTimeV2);
    legacy.validate_family(&resources, false).unwrap();
    wire["family"] = json!("IndependentTemporalV1");
    wire["relationVisibility"] = json!({"targetRelation":"HistoricalOnly"});
    wire["linkTraining"] = json!({"experts":{"discovery":1}});
    wire["validationMetric"] = json!("NdcgAtK");
    let valid: TrainingModel = serde_json::from_value(wire.clone()).unwrap();
    valid.validate_family(&resources, true).unwrap();
    assert!(valid.validate_family(&resources, false).is_err());
    for (path, replacement) in [
        ("/validationMetric", json!("RecallAtK")),
        ("/validationMetric", Value::Null),
        ("/relationVisibility/targetRelation", json!("Masked")),
        ("/linkTraining", Value::Null),
        (
            "/linkTraining",
            json!({"experts":{},"pairFeatures":"HistoryV1","negativeSampling":"UniformEligible"}),
        ),
        (
            "/linkTraining",
            json!({"experts":{"repeat":1},"loss":"BprWithBce"}),
        ),
        (
            "/linkTraining",
            json!({"experts":{"repeat":1},"negativeSampling":"MixedHard","hardPoolSize":4}),
        ),
        (
            "/linkTraining",
            json!({"experts":{"repeat":1},"negativeSampling":"Stratified"}),
        ),
    ] {
        let mut invalid = wire.clone();
        *invalid.pointer_mut(path).unwrap() = replacement;
        let model: TrainingModel = serde_json::from_value(invalid.clone()).unwrap();
        assert!(
            model.validate_family(&resources, true).is_err(),
            "{invalid}"
        );
    }
    let mut stepped = valid.clone();
    stepped.validation_interval_steps = Some(1);
    assert!(stepped.validate_family(&resources, true).is_err());
    resources.limits = Some([("nvidia.com/gpu".into(), "1".into())].into());
    assert!(valid.validate_family(&resources, true).is_err());
    resources.requests = resources.limits.take().unwrap();
    assert!(valid.validate_family(&resources, true).is_err());
    resources.limits = Some(resources.requests.clone());
    valid.validate_family(&resources, true).unwrap();
    wire["linkTraining"]["experts"] = json!({"repeat":1});
    let implicit: TrainingModel = serde_json::from_value(wire.clone()).unwrap();
    implicit.validate_family(&resources, true).unwrap();
    wire["linkTraining"]["experts"]["discovery"] = json!(0);
    let repeat_only: TrainingModel = serde_json::from_value(wire).unwrap();
    assert!(repeat_only.validate_family(&resources, true).is_err());
    resources.limits = Some([("nvidia.com/gpu".into(), "2".into())].into());
    assert!(valid.validate_family(&resources, true).is_err());
    resources.requests = resources.limits.clone().unwrap();
    assert!(valid.validate_family(&resources, true).is_err());
    resources.requests.clear();
    resources.limits = None;
    repeat_only.validate_family(&resources, true).unwrap();
}

#[test]
fn factorized_temporal_ranking_accepts_only_cpu_or_one_discovery_gpu() {
    use prokrust_api::{ModelFamily, ResourceRequirements};
    let model: TrainingModel = serde_json::from_value(json!({
        "family":"IndependentTemporalV2", "hiddenDimension":8, "layers":1,
        "fanout":[2], "temporalStrategy":"Last", "dropout":0.0, "learningRate":0.01,
        "batchSize":2, "maxEpochs":1, "earlyStoppingPatience":1, "validationMetric":"NdcgAtK",
        "relationVisibility":{"targetRelation":"HistoricalOnly"},
        "linkTraining":{"experts":{"repeat":1,"discovery":0.5,"seasonality":0.25}}
    }))
    .unwrap();
    assert_eq!(model.family, ModelFamily::IndependentTemporalV2);
    assert_eq!(json!(model)["family"], "IndependentTemporalV2");
    let cpu: ResourceRequirements =
        serde_json::from_value(json!({"requests":{"cpu":"2"}})).unwrap();
    model.validate_family(&cpu, true).unwrap();
    assert!(model.validate_family(&cpu, false).is_err());
    let cuda = serde_json::from_value(
        json!({"requests":{"nvidia.com/gpu":"1"},"limits":{"nvidia.com/gpu":"1"}}),
    )
    .unwrap();
    model.validate_family(&cuda, true).unwrap();
    let mut repeat_only = json!(model);
    repeat_only["linkTraining"]["experts"]["discovery"] = json!(0.);
    let repeat_only: TrainingModel = serde_json::from_value(repeat_only).unwrap();
    assert!(repeat_only.validate_family(&cuda, true).is_err());
    repeat_only.validate_family(&cpu, true).unwrap();
    for raw in [
        json!({"requests":{"nvidia.com/gpu":"1"}}),
        json!({"requests":{"cpu":"2"},"limits":{"nvidia.com/gpu":"1"}}),
        json!({"requests":{"nvidia.com/gpu":"2"},"limits":{"nvidia.com/gpu":"2"}}),
        json!({"requests":{"nvidia.com/gpu":"0"},"limits":{"nvidia.com/gpu":"0"}}),
    ] {
        let resources = serde_json::from_value(raw).unwrap();
        assert!(model.validate_family(&resources, true).is_err());
    }
    for (field, replacement) in [
        ("validationMetric", json!("RecallAtK")),
        ("validationIntervalSteps", json!(1)),
        ("relationVisibility", json!({"targetRelation":"Masked"})),
        ("linkTraining", Value::Null),
        ("linkTraining", json!({"experts":{}})),
        (
            "linkTraining",
            json!({"experts":{"repeat":1},"loss":"BprWithBce"}),
        ),
        (
            "linkTraining",
            json!({"experts":{"discovery":1},"excludeSeen":true}),
        ),
    ] {
        let mut wire = json!(model);
        wire[field] = replacement;
        let invalid: TrainingModel = serde_json::from_value(wire).unwrap();
        assert!(invalid.validate_family(&cpu, true).is_err(), "{field}");
    }
}
