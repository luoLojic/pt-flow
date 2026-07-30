import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Alert, Button, Form, InputNumber, Modal, Popconfirm, Segmented, Select, Skeleton, Switch, Table, Tag, Tooltip, Typography, message } from 'antd'
import { ChevronDown, ChevronUp, Eye, Pencil, Plus, Trash2 } from 'lucide-react'
import { api, type ConditionField, type ConditionOperator, type ConditionValue, type DeletionPolicyConfig, type ExpressionConfig, type SortConfig, type SortField } from '../api'
import { AddButton, ConfigError, ConfigLoading, EmptyList, PageHeader } from '../components'
import { useConfig, useSaveConfig } from '../config-hooks'
import { createId, formatBytes, GB, HOUR, MB } from '../config-utils'

const { Text } = Typography
const fieldOptions = [
  { value: 'seeding_time', label: '做种时间' }, { value: 'size', label: '种子大小' }, { value: 'ratio', label: '分享率' },
  { value: 'is_complete', label: '是否完成' }, { value: 'upload_speed', label: '当前上传速度' }, { value: 'uploaded_bytes', label: '累计上传量' },
]
const numericOperators = [
  { value: 'greater_than', label: '>' }, { value: 'greater_than_or_equal', label: '>=' }, { value: 'less_than', label: '<' },
  { value: 'less_than_or_equal', label: '<=' }, { value: 'inside_closed_range', label: '闭区间内' }, { value: 'outside_closed_range', label: '闭区间外' },
]
const sortFields: { value: SortField; label: string }[] = [
  { value: 'seeding_time', label: '做种时间' }, { value: 'size', label: '种子大小' }, { value: 'ratio', label: '分享率' },
  { value: 'upload_speed', label: '上传速度' }, { value: 'uploaded_bytes', label: '累计上传量' }, { value: 'completed_at', label: '完成时间' }, { value: 'added_at', label: '添加时间' },
]
const stateLabels = { normal: '空间正常', reclaiming: '等待回收', waiting_no_candidate: '无可删候选', offline: '下载器离线', space_unknown: '空间未知', rule_suspended: '规则暂停' }
const fieldLabel = (field: ConditionField) => fieldOptions.find((item) => item.value === field)?.label ?? field

const defaultCondition = (): ExpressionConfig => ({ node: 'condition', field: 'ratio', operator: 'greater_than', value: { kind: 'number', value: 1 } })
const defaultExpression = (): ExpressionConfig => ({ node: 'group', operator: 'and', children: [defaultCondition()] })

function scaleFor(field: ConditionField) {
  if (field === 'seeding_time') return { value: HOUR, unit: '小时' }
  if (field === 'size' || field === 'uploaded_bytes') return { value: GB, unit: 'GB' }
  if (field === 'upload_speed') return { value: MB, unit: 'MB/s' }
  return { value: 1, unit: '' }
}

function ConditionValueEditor({ field, operator, value, onChange }: { field: ConditionField; operator: ConditionOperator; value: ConditionValue; onChange: (value: ConditionValue) => void }) {
  if (field === 'is_complete') return <Segmented value={value.kind === 'boolean' ? value.value : true} options={[{ value: true, label: '是' }, { value: false, label: '否' }]} onChange={(selected) => onChange({ kind: 'boolean', value: Boolean(selected) })} />
  const scale = scaleFor(field)
  const range = operator === 'inside_closed_range' || operator === 'outside_closed_range'
  if (range) {
    const current = value.kind === 'range' ? value : { kind: 'range' as const, min: 0, max: 1 * scale.value }
    return <div className="range-inputs"><InputNumber min={0} precision={2} value={current.min / scale.value} onChange={(next) => onChange({ ...current, min: Number(next ?? 0) * scale.value })} /><span>至</span><InputNumber min={0} precision={2} value={current.max / scale.value} onChange={(next) => onChange({ ...current, max: Number(next ?? 0) * scale.value })} /><span>{scale.unit}</span></div>
  }
  const current = value.kind === 'number' ? value.value : 0
  return <InputNumber min={0} precision={2} value={current / scale.value} addonAfter={scale.unit || undefined} onChange={(next) => onChange({ kind: 'number', value: Number(next ?? 0) * scale.value })} />
}

function ExpressionEditor({ value, onChange, onRemove, root = false }: { value: ExpressionConfig; onChange: (value: ExpressionConfig) => void; onRemove?: () => void; root?: boolean }) {
  if (value.node === 'condition') {
    const operators = value.field === 'is_complete' ? [{ value: 'is', label: '是/否' }] : numericOperators
    return <div className="expression-condition">
      <Select value={value.field} options={fieldOptions} onChange={(field: ConditionField) => onChange(field === 'is_complete' ? { node: 'condition', field, operator: 'is', value: { kind: 'boolean', value: true } } : { node: 'condition', field, operator: 'greater_than', value: { kind: 'number', value: 0 } })} />
      <Select value={value.operator} options={operators} onChange={(operator: ConditionOperator) => onChange({ ...value, operator, value: operator === 'inside_closed_range' || operator === 'outside_closed_range' ? { kind: 'range', min: 0, max: scaleFor(value.field).value } : value.value.kind === 'number' ? value.value : { kind: 'number', value: 0 } })} />
      <ConditionValueEditor field={value.field} operator={value.operator} value={value.value} onChange={(next) => onChange({ ...value, value: next })} />
      <Tooltip title="删除条件"><Button type="text" danger icon={<Trash2 size={15} />} onClick={onRemove} /></Tooltip>
    </div>
  }
  return <div className={`expression-group ${root ? 'root-group' : ''}`}>
    <div className="expression-group-header">
      <Segmented size="small" value={value.operator} options={[{ value: 'and', label: '且' }, { value: 'or', label: '或' }]} onChange={(operator) => onChange({ ...value, operator: operator as 'and' | 'or' })} />
      <div className="expression-actions"><Button size="small" icon={<Plus size={14} />} onClick={() => onChange({ ...value, children: [...value.children, defaultCondition()] })}>条件</Button><Button size="small" icon={<Plus size={14} />} onClick={() => onChange({ ...value, children: [...value.children, { node: 'group', operator: 'and', children: [defaultCondition()] }] })}>分组</Button>{!root && <Tooltip title="删除分组"><Button size="small" type="text" danger icon={<Trash2 size={14} />} onClick={onRemove} /></Tooltip>}</div>
    </div>
    <div className="expression-children">{value.children.map((child, index) => <ExpressionEditor key={index} value={child} onChange={(next) => onChange({ ...value, children: value.children.map((saved, childIndex) => childIndex === index ? next : saved) })} onRemove={() => onChange({ ...value, children: value.children.filter((_, childIndex) => childIndex !== index) })} />)}</div>
  </div>
}

export default function DeletionPoliciesPage() {
  const query = useConfig()
  const save = useSaveConfig()
  const [form] = Form.useForm<{ downloader_id: string; enabled: boolean }>()
  const [editing, setEditing] = useState<DeletionPolicyConfig | null>()
  const [expression, setExpression] = useState<ExpressionConfig>(defaultExpression())
  const [sort, setSort] = useState<SortConfig[]>([{ field: 'seeding_time', direction: 'desc' }])
  const [previewPolicyId, setPreviewPolicyId] = useState<string>()
  const [previewPage, setPreviewPage] = useState(1)
  const preview = useQuery({
    queryKey: ['deletion-preview', previewPolicyId],
    queryFn: () => api.previewDeletionPolicy(previewPolicyId!),
    enabled: Boolean(previewPolicyId),
    refetchOnWindowFocus: false,
  })
  if (query.isLoading) return <ConfigLoading />
  if (query.isError || !query.data) return <ConfigError />
  const current = query.data
  const availableDownloaders = current.config.downloaders.filter((item) => !current.config.deletion_policies.some((policy) => policy.downloader_id === item.id) || item.id === editing?.downloader_id)

  const openEditor = (policy?: DeletionPolicyConfig) => {
    setEditing(policy ?? null)
    setExpression(policy?.expression ?? defaultExpression())
    setSort(policy?.sort.length ? policy.sort : [{ field: 'seeding_time', direction: 'desc' }])
    form.setFieldsValue({ downloader_id: policy?.downloader_id ?? availableDownloaders[0]?.id, enabled: policy?.enabled ?? true })
  }
  const closeEditor = () => { setEditing(undefined); form.resetFields() }
  const openPreview = (policyId: string) => { setPreviewPage(1); setPreviewPolicyId(policyId) }
  const closePreview = () => { setPreviewPage(1); setPreviewPolicyId(undefined) }
  const submit = (values: { downloader_id: string; enabled: boolean }) => {
    if (expression.node === 'group' && expression.children.length === 0) { message.error('删除表达式至少需要一个条件'); return }
    const id = editing?.id ?? createId('deletion-policy')
    const policy: DeletionPolicyConfig = { id, downloader_id: values.downloader_id, enabled: values.enabled, expression, sort }
    const policies = editing ? current.config.deletion_policies.map((saved) => saved.id === id ? policy : saved) : [...current.config.deletion_policies, policy]
    save.mutate({ current, config: { ...current.config, deletion_policies: policies } }, { onSuccess: closeEditor })
  }
  const downloaderName = (id: string) => current.config.downloaders.find((item) => item.id === id)?.name ?? id
  const moveSort = (index: number, direction: -1 | 1) => {
    const target = index + direction
    if (target < 0 || target >= sort.length) return
    const next = [...sort]; [next[index], next[target]] = [next[target], next[index]]; setSort(next)
  }

  return <>
    <PageHeader title="删除策略" description="磁盘空间不足时，仅删除完整表达式命中的托管种子" action={<AddButton label="创建策略" onClick={() => openEditor()} disabled={availableDownloaders.length === 0} />} />
    {current.config.deletion_policies.length === 0 ? <EmptyList description="尚未创建删除策略" /> : <Table rowKey="id" dataSource={current.config.deletion_policies} pagination={false} columns={[
      { title: '下载器', dataIndex: 'downloader_id', render: downloaderName }, { title: '表达式', dataIndex: 'expression', render: (value: ExpressionConfig | null) => value ? '已配置' : '未配置' },
      { title: '排序级数', dataIndex: 'sort', render: (value: SortConfig[]) => value.length }, { title: '状态', dataIndex: 'enabled', render: (enabled: boolean) => <Tag color={enabled ? 'green' : 'default'}>{enabled ? '启用' : '停用'}</Tag> },
      { title: '操作', width: 140, render: (_, policy) => <div className="row-actions"><Tooltip title="命中预览（不会删除）"><Button type="text" icon={<Eye size={16} />} onClick={() => openPreview(policy.id)} /></Tooltip><Tooltip title="编辑"><Button type="text" icon={<Pencil size={16} />} onClick={() => openEditor(policy)} /></Tooltip><Popconfirm title="删除这个策略？" onConfirm={() => save.mutate({ current, config: { ...current.config, deletion_policies: current.config.deletion_policies.filter((saved) => saved.id !== policy.id) } })}><Tooltip title="删除"><Button type="text" danger icon={<Trash2 size={16} />} /></Tooltip></Popconfirm></div> },
    ]} />}
    <Modal width={920} title={editing ? '编辑删除策略' : '创建删除策略'} open={editing !== undefined} onCancel={closeEditor} onOk={() => form.submit()} confirmLoading={save.isPending} destroyOnHidden>
      <Form form={form} layout="vertical" requiredMark={false} onFinish={submit}><div className="form-grid"><Form.Item name="downloader_id" label="下载器" rules={[{ required: true }]}><Select options={availableDownloaders.map((item) => ({ value: item.id, label: item.name }))} /></Form.Item><Form.Item name="enabled" label="启用策略" valuePropName="checked"><Switch /></Form.Item></div></Form>
      <div className="editor-section"><div className="editor-section-title"><Text strong>候选表达式</Text></div><ExpressionEditor value={expression} onChange={setExpression} root /></div>
      <div className="editor-section"><div className="editor-section-title"><Text strong>候选排序</Text><Button size="small" icon={<Plus size={14} />} onClick={() => setSort([...sort, { field: 'size', direction: 'desc' }])}>添加排序</Button></div>
        <div className="sort-list">{sort.map((item, index) => <div className="sort-row" key={index}><Select value={item.field} options={sortFields} onChange={(field: SortField) => setSort(sort.map((saved, savedIndex) => savedIndex === index ? { ...saved, field } : saved))} /><Segmented value={item.direction} options={[{ value: 'asc', label: '升序' }, { value: 'desc', label: '降序' }]} onChange={(direction) => setSort(sort.map((saved, savedIndex) => savedIndex === index ? { ...saved, direction: direction as 'asc' | 'desc' } : saved))} /><div className="row-actions"><Button type="text" icon={<ChevronUp size={15} />} disabled={index === 0} onClick={() => moveSort(index, -1)} /><Button type="text" icon={<ChevronDown size={15} />} disabled={index === sort.length - 1} onClick={() => moveSort(index, 1)} /><Button type="text" danger icon={<Trash2 size={15} />} onClick={() => setSort(sort.filter((_, savedIndex) => savedIndex !== index))} /></div></div>)}</div>
      </div>
    </Modal>
    <Modal width={1100} title="删除策略命中预览（只读）" open={Boolean(previewPolicyId)} onCancel={closePreview} footer={null} destroyOnHidden>
      {preview.isLoading ? <Skeleton active /> : preview.isError || !preview.data ? <Alert type="error" showIcon message="无法读取删除预览" description={(preview.error as Error | undefined)?.message} /> : <>
        <Alert type={preview.data.global_paused ? 'error' : preview.data.free_space_bytes <= preview.data.threshold_bytes ? 'warning' : 'info'} showIcon message={`${stateLabels[preview.data.state]}：${preview.data.candidate_count} / ${preview.data.managed_count} 个受管任务明确命中`} description={`剩余空间 ${formatBytes(preview.data.free_space_bytes)}，阈值 ${formatBytes(preview.data.threshold_bytes)}。qBittorrent 中手工放入 pt-flow 分类的任务也受删除策略管理；预览本身不会写入记录或执行删除。`} />
        <Table className="preview-table" size="small" rowKey="infohash" dataSource={preview.data.torrents} pagination={{ current: previewPage, pageSize: 10, showSizeChanger: false, onChange: setPreviewPage }} scroll={{ x: 980 }} columns={[
          { title: '顺序', width: 64, render: (_, __, index) => (previewPage - 1) * 10 + index + 1 },
          { title: '名称', dataIndex: 'name', ellipsis: true, width: 260 },
          { title: '来源', dataIndex: 'category_adopted', width: 100, render: (adopted: boolean) => <Tag color={adopted ? 'blue' : 'default'}>{adopted ? '手工分类' : '自动添加'}</Tag> },
          { title: '结果', dataIndex: 'expression_result', width: 90, render: (result: 'true' | 'false' | 'unknown') => <Tag color={result === 'true' ? 'red' : result === 'unknown' ? 'orange' : 'default'}>{result === 'true' ? '候选' : result === 'unknown' ? '数据不足' : '不命中'}</Tag> },
          { title: '大小', dataIndex: 'size_bytes', width: 110, render: formatBytes },
          { title: '做种时间', dataIndex: 'seeding_time_secs', width: 110, render: (value: number | null) => value == null ? '--' : `${(value / HOUR).toFixed(1)} 小时` },
          { title: '分享率', dataIndex: 'ratio', width: 90, render: (value: string | null) => value ?? '--' },
          { title: '上传速度', dataIndex: 'upload_speed_bytes_per_sec', width: 110, render: (value: number | null) => value == null ? '--' : `${formatBytes(value)}/s` },
          { title: '累计上传', dataIndex: 'uploaded_bytes', width: 110, render: formatBytes },
          { title: '条件明细', dataIndex: 'conditions', width: 120, render: (conditions) => <Tooltip title={<div>{conditions.map((condition: { field: ConditionField; result: 'true' | 'false' | 'unknown'; actual: string }, index: number) => <div key={index}>{fieldLabel(condition.field)}：{condition.actual}（{condition.result}）</div>)}</div>}><Button type="link" size="small">查看 {conditions.length} 项</Button></Tooltip> },
        ]} />
      </>}
    </Modal>
  </>
}
