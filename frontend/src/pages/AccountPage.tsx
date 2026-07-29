import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Alert, Button, Form, Input, message } from 'antd'
import { KeyRound } from 'lucide-react'
import { ApiError, api } from '../api'
import { PageHeader } from '../components'

type PasswordForm = { current_password: string; new_password: string; confirm_password: string }

export default function AccountPage() {
  const [form] = Form.useForm<PasswordForm>()
  const [error, setError] = useState<string>()
  const queryClient = useQueryClient()
  const change = useMutation({
    mutationFn: (values: PasswordForm) => api.changePassword(values.current_password, values.new_password),
    onSuccess: () => {
      queryClient.clear()
      message.success('密码已修改，请重新登录')
      window.location.assign('/login')
    },
    onError: (requestError: ApiError) => setError(requestError.message),
  })
  return (
    <>
      <PageHeader title="管理员" description="修改唯一管理员账号的登录密码" />
      <Form className="account-form" form={form} layout="vertical" requiredMark={false} onFinish={(values) => { setError(undefined); change.mutate(values) }}>
        {error && <Alert className="form-alert" type="error" showIcon message={error} />}
        <Form.Item name="current_password" label="当前密码" rules={[{ required: true }]}><Input.Password autoComplete="current-password" /></Form.Item>
        <Form.Item name="new_password" label="新密码" rules={[{ required: true }, { min: 8, max: 256 }]}><Input.Password autoComplete="new-password" /></Form.Item>
        <Form.Item name="confirm_password" label="确认新密码" dependencies={['new_password']} rules={[{ required: true }, ({ getFieldValue }) => ({ validator(_, value) { return !value || getFieldValue('new_password') === value ? Promise.resolve() : Promise.reject(new Error('两次输入的密码不一致')) } })]}><Input.Password autoComplete="new-password" /></Form.Item>
        <Button type="primary" htmlType="submit" icon={<KeyRound size={16} />} loading={change.isPending}>修改密码</Button>
      </Form>
    </>
  )
}
