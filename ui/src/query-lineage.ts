import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { Kind } from './api'
import { array, field } from './resources'

type ResourceLists = Partial<Record<Kind, Resource[]>>
type ProducerKind = 'TrainingStudy' | 'TrainingRun' | 'Model'
type Pin = { name?: string; uid?: string; digest?: string }

function stringAt(value: unknown, path: string) {
  const entry = field(value, path)
  return typeof entry === 'string' && entry ? entry : undefined
}

function pin(value: unknown): Pin {
  return {
    name: stringAt(value, 'name'),
    uid: stringAt(value, 'uid'),
    digest: stringAt(value, 'artifactDigest'),
  }
}

function conflicts(a: Pin, b: Pin) {
  return (['name', 'uid', 'digest'] as const).some((key) => a[key] && b[key] && a[key] !== b[key])
}

function createdAfter(resource: Resource, source: Resource) {
  return Date.parse(resource.creationTimestamp) > Date.parse(source.creationTimestamp)
}

function pending(resource: Resource) {
  const phase = stringAt(resource.status, 'phase')
  return (
    !resource.deletionTimestamp &&
    (!phase ||
      ['Pending', 'Validating', 'WaitingForDependencies', 'WaitingForProducerCapacity'].includes(
        phase,
      )) &&
    ![
      'input',
      'result',
      'executionDigest',
      'workflowRef',
      'resolved',
      'loadedModelDigest',
      'startedAt',
      'sourceResolution',
      'outputs.model',
    ].some((path) => field(resource.status, path))
  )
}

function producerKind(kind: string | undefined): kind is ProducerKind {
  return kind === 'TrainingStudy' || kind === 'TrainingRun' || kind === 'Model'
}

/**
 * Scope listed resources to a selected query in its namespace, preserving list order.
 * Controller pins and exact child references take precedence. Standalone TrainingRuns
 * expose only a query name, so creation order can establish intent for the current
 * query UID but cannot verify the revision used by the run. History can span
 * revisions of that query. Matching content alone never establishes lineage.
 */
export function queryResources(query: Resource, resources: ResourceLists): ResourceLists {
  if (!query.namespace || !query.name || !query.uid) return {}

  const rows = (kind: Kind) =>
    (resources[kind] ?? []).filter(
      (resource) => resource.namespace === query.namespace && resource.uid,
    )
  const sameQueryIntent = (resource: Resource, path: string) =>
    stringAt(resource.spec, path) === query.name && createdAfter(resource, query)

  const studies = rows('TrainingStudy')
  const scopedStudies = studies.filter((study) => {
    const queryPin = field(study.status, 'pinnedInputs.query')
    if (!queryPin) {
      return (
        !field(study.status, 'pinnedInputs') &&
        !array(field(study.status, 'trials')).length &&
        pending(study) &&
        sameQueryIntent(study, 'template.queryRef.name')
      )
    }
    const intendedName = stringAt(study.spec, 'template.queryRef.name')
    return (
      stringAt(queryPin, 'uid') === query.uid &&
      stringAt(queryPin, 'name') === query.name &&
      (!intendedName || intendedName === query.name)
    )
  })
  const studiesByUid = new Map(studies.map((study) => [study.uid, study]))
  const scopedStudyUids = new Set(scopedStudies.map((study) => study.uid))
  const trialOwners = new Map<string, Set<string>>()
  for (const study of studies) {
    const trialPins = array(field(study.status, 'trials')).map((trial) =>
      field(trial, 'trainingRun'),
    )
    trialPins.push(field(study.status, 'winner.trainingRun'))
    for (const ref of trialPins) {
      const { name, uid } = pin(ref)
      if (!name || !uid) continue
      const key = `${name}/${uid}`
      const owners = trialOwners.get(key) ?? new Set<string>()
      owners.add(study.uid)
      trialOwners.set(key, owners)
    }
  }

  const runs = rows('TrainingRun')
  const scopedRuns = runs.filter((run) => {
    const studyUid = run.annotations['ml.prokrust.ai/training-study-uid']
    const labeledStudyUid = run.labels['ml.prokrust.ai/training-study-uid']
    if (studyUid && labeledStudyUid && studyUid !== labeledStudyUid) return false
    const ownerUid = studyUid || labeledStudyUid
    const exactOwners = trialOwners.get(`${run.name}/${run.uid}`)
    if (exactOwners) {
      const intendedName = stringAt(run.spec, 'queryRef.name')
      return (
        (!ownerUid || exactOwners.has(ownerUid)) &&
        (!intendedName || intendedName === query.name) &&
        [...exactOwners].every((uid) => scopedStudyUids.has(uid))
      )
    }
    if (ownerUid) {
      const study = studiesByUid.get(ownerUid)
      return Boolean(
        study &&
        scopedStudyUids.has(ownerUid) &&
        pending(run) &&
        createdAfter(run, study) &&
        sameQueryIntent(run, 'queryRef.name'),
      )
    }
    return sameQueryIntent(run, 'queryRef.name')
  })
  const scopedRunUids = new Set(scopedRuns.map((run) => run.uid))
  const runsByName = new Map(runs.map((run) => [run.name, run]))

  const models = rows('Model')
  const scopedModels = models.filter((model) => {
    const { name, uid } = pin(field(model.spec, 'trainingRunRef'))
    if (!name || !uid) return false
    const run = runsByName.get(name)
    const owners = trialOwners.get(`${name}/${uid}`)
    const exactRun = run?.uid === uid ? run : undefined
    const frozenQuery = field(model.status, 'trainingQueryRef')
    const linked = frozenQuery
      ? stringAt(frozenQuery, 'name') === query.name && stringAt(frozenQuery, 'uid') === query.uid
      : run
        ? Boolean(exactRun && scopedRunUids.has(uid))
        : owners && [...owners].every((owner) => scopedStudyUids.has(owner))
    return (
      linked &&
      !conflicts(pin(field(exactRun?.status, 'outputs.model')), {
        name: model.name,
        uid: model.uid,
        digest: stringAt(model.spec, 'artifact.digest'),
      })
    )
  })

  const all = { TrainingStudy: studies, TrainingRun: runs, Model: models }
  const scoped = { TrainingStudy: scopedStudies, TrainingRun: scopedRuns, Model: scopedModels }
  const byName = (kind: ProducerKind) => new Map(all[kind].map((row) => [row.name, row]))
  const byUid = (kind: ProducerKind) => new Map(all[kind].map((row) => [row.uid, row]))
  const named = {
    TrainingStudy: byName('TrainingStudy'),
    TrainingRun: byName('TrainingRun'),
    Model: byName('Model'),
  }
  const identified = {
    TrainingStudy: byUid('TrainingStudy'),
    TrainingRun: byUid('TrainingRun'),
    Model: byUid('Model'),
  }
  const scopeUids = {
    TrainingStudy: scopedStudyUids,
    TrainingRun: scopedRunUids,
    Model: new Set(scopedModels.map((model) => model.uid)),
  }

  function sourceMatches(consumer: Resource) {
    const source = field(consumer.spec, 'modelSource')
    const kind = stringAt(source, 'kind')
    const name = stringAt(source, 'name')
    const expectedUid = stringAt(source, 'expected.producerUid')
    const expectedOutput = pin(field(source, 'expected.output'))
    const binding = field(consumer.status, 'sourceBindings.model')
    const boundKind = stringAt(binding, 'producer.kind')
    const boundProducer = pin(field(binding, 'producer'))
    const boundRun = pin(field(binding, 'trainingRun'))
    const boundOutput = pin(field(binding, 'output'))
    const resolved = pin(field(consumer.status, 'resolved.modelRef'))
    if (binding && (!producerKind(boundKind) || !boundProducer.name || !boundProducer.uid))
      return false
    if (
      (field(binding, 'trainingRun') && !boundRun.uid) ||
      (field(binding, 'output') && !boundOutput.uid) ||
      (field(consumer.status, 'resolved.modelRef') && !resolved.uid)
    )
      return false
    if (
      (kind && boundKind && kind !== boundKind) ||
      conflicts({ name, uid: expectedUid }, boundProducer)
    )
      return false

    const sourceKind = boundKind ?? kind
    const producer = binding ? boundProducer : { name, uid: expectedUid }
    const outputPins = [expectedOutput, boundOutput, resolved]
    if (sourceKind === 'Model') outputPins.push(producer)
    if (outputPins.some((a) => outputPins.some((b) => conflicts(a, b)))) return false
    if (sourceKind === 'TrainingRun' && conflicts(producer, boundRun)) return false

    let exactMatch = false
    const references: [ProducerKind, Pin][] = [
      ['TrainingRun', boundRun],
      ...outputPins.map((output): [ProducerKind, Pin] => ['Model', output]),
    ]
    if (producerKind(sourceKind) && sourceKind !== 'Model') references.push([sourceKind, producer])
    for (const [referenceKind, reference] of references) {
      if (!reference.uid) continue
      const current = reference.name && named[referenceKind].get(reference.name)
      const target = identified[referenceKind].get(reference.uid)
      if (current && current.uid !== reference.uid) return false
      if (!target) continue
      if (
        !scopeUids[referenceKind].has(target.uid) ||
        (reference.name && reference.name !== target.name)
      )
        return false
      if (referenceKind === 'Model') {
        if (conflicts(reference, { digest: stringAt(target.spec, 'artifact.digest') })) return false
        const trainingRun = pin(field(target.spec, 'trainingRunRef'))
        if (
          conflicts(trainingRun, boundRun) ||
          (sourceKind === 'TrainingRun' && conflicts(trainingRun, producer))
        )
          return false
      }
      if (referenceKind === sourceKind && reference.uid === producer.uid) {
        const declaredOutput = pin(field(target.status, 'outputs.model'))
        if (outputPins.some((output) => conflicts(output, declaredOutput))) return false
        if (
          referenceKind === 'TrainingStudy' &&
          conflicts(boundRun, pin(field(target.status, 'winner.trainingRun')))
        )
          return false
      }
      exactMatch = true
    }
    if (exactMatch) return true
    if (binding || references.some(([, reference]) => reference.uid) || !pending(consumer))
      return false
    if (!producerKind(sourceKind) || !name) return false

    const intendedProducer = named[sourceKind].get(name)
    return Boolean(
      intendedProducer &&
      scopeUids[sourceKind].has(intendedProducer.uid) &&
      createdAfter(consumer, intendedProducer) &&
      createdAfter(consumer, query) &&
      (sourceKind !== 'Model' ||
        !conflicts(expectedOutput, { digest: stringAt(intendedProducer.spec, 'artifact.digest') })),
    )
  }

  return {
    ...scoped,
    PredictionRun: rows('PredictionRun').filter(sourceMatches),
    InferenceEndpoint: rows('InferenceEndpoint').filter(sourceMatches),
  }
}
